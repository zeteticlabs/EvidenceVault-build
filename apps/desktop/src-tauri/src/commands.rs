//! The Tauri commands: thin wrappers that move each call onto a blocking worker and into
//! [`Core`]. Argument names are snake_case (`rename_all = "snake_case"`), matching
//! `apps/desktop/ui/src/ipc-types.ts`. Passphrases and passwords are wrapped in
//! `SecretString` on arrival and the incoming `String` is zeroized.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;
use vault_core::{Document, Note, SecretString};
use zeroize::Zeroize;

use crate::assistant::{AskRequest, AssistantStatus, ModelOption};
use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::types::{
    AppState, CaseHome, ChatExportChoices, ChatExportInfo, ContextMode, DiscoveredSources,
    ExportPreview, ExportSpec, ImportSelection, JobStarted, LockReason, MessageContext, OpenCase,
    People, Settings, SourceSessionInfo, SourceSpec, TagInfo, UiDestroyReport, UiTimelinePage,
    UiTimelineQuery, UiVerifyReport,
};
use crate::types::{
    CasePath, MorningReview, OvernightPlan, OvernightStatus, PatternCandidate, PatternDecision,
    PatternMetrics, PatternMetricsQuery, PowerStatus, ui_path,
};

type CoreState<'a> = State<'a, Arc<Core>>;

/// Wraps a secret from the UI and wipes the plain `String`.
pub fn secret(mut plain: String) -> SecretString {
    let s = SecretString::from(plain.as_str());
    plain.zeroize();
    s
}

/// Runs `f` on a blocking worker so the window never waits on disk, crypto or SQLite.
/// Every command but `app_state` counts as activity for the auto-lock.
async fn blocking<T: Send + 'static>(
    core: &CoreState<'_>,
    touch: bool,
    f: impl FnOnce(&Arc<Core>) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let core = Arc::clone(core.inner());
    tauri::async_runtime::spawn_blocking(move || {
        if touch {
            core.activity();
        }
        f(&core)
    })
    .await
    .map_err(|_| ApiError::internal("Something went wrong inside the app. Please try again."))?
}

/// `app_state()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn app_state(core: CoreState<'_>) -> ApiResult<AppState> {
    blocking(&core, false, |c| Ok(c.app_state())).await
}

/// `acknowledge_disclaimer()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn acknowledge_disclaimer(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, true, |c| c.acknowledge_disclaimer()).await
}

/// `settings_get()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_get(core: CoreState<'_>) -> ApiResult<Settings> {
    blocking(&core, true, |c| Ok(c.settings())).await
}

/// `settings_set(settings)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set(core: CoreState<'_>, settings: Settings) -> ApiResult<Settings> {
    blocking(&core, true, move |c| c.settings_set(settings)).await
}

/// `activity()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn activity(core: CoreState<'_>) -> ApiResult<()> {
    core.activity();
    Ok(())
}

/// `vault_create(dir, case_name, passphrase)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn vault_create(
    core: CoreState<'_>,
    dir: String,
    case_name: String,
    passphrase: String,
) -> ApiResult<OpenCase> {
    let passphrase = secret(passphrase);
    blocking(&core, true, move |c| {
        c.vault_create(&PathBuf::from(dir), &case_name, &passphrase)
    })
    .await
}

/// `vault_open(dir, passphrase)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn vault_open(
    core: CoreState<'_>,
    dir: String,
    passphrase: String,
) -> ApiResult<OpenCase> {
    let passphrase = secret(passphrase);
    blocking(&core, true, move |c| {
        c.vault_open(&PathBuf::from(dir), &passphrase)
    })
    .await
}

/// `vault_lock()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn vault_lock(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, false, |c| {
        c.lock_case(LockReason::User);
        Ok(())
    })
    .await
}

/// `case_overview()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn case_overview(core: CoreState<'_>) -> ApiResult<CaseHome> {
    blocking(&core, true, |c| c.case_overview()).await
}

/// `sources_discover()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn sources_discover(core: CoreState<'_>) -> ApiResult<DiscoveredSources> {
    blocking(&core, true, |c| Ok(c.sources_discover())).await
}

/// `source_open(spec, password)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn source_open(
    core: CoreState<'_>,
    spec: SourceSpec,
    password: Option<String>,
) -> ApiResult<SourceSessionInfo> {
    let password = password.filter(|p| !p.is_empty()).map(secret);
    blocking(&core, true, move |c| c.source_open(&spec, password)).await
}

/// `source_threads(session)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn source_threads(
    core: CoreState<'_>,
    session: String,
) -> ApiResult<Vec<ingest_imessage::ThreadSummary>> {
    blocking(&core, true, move |c| c.source_threads(&session)).await
}

/// `source_close(session)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn source_close(core: CoreState<'_>, session: String) -> ApiResult<()> {
    blocking(&core, true, move |c| {
        c.source_close(&session);
        Ok(())
    })
    .await
}

/// `chat_export_preview(path)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn chat_export_preview(core: CoreState<'_>, path: String) -> ApiResult<ChatExportInfo> {
    blocking(&core, true, move |c| {
        c.chat_export_preview(&PathBuf::from(path))
    })
    .await
}

/// `chat_export_import(path, owner_name, time_zone, date_order)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn chat_export_import(
    core: CoreState<'_>,
    path: String,
    owner_name: Option<String>,
    time_zone: Option<String>,
    date_order: Option<ingest_whatsapp::DateOrder>,
) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| {
        c.chat_export_import(
            PathBuf::from(path),
            ChatExportChoices {
                owner_name,
                time_zone,
                date_order,
            },
        )
    })
    .await
}

/// `import_start(session, selection)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn import_start(
    core: CoreState<'_>,
    session: String,
    selection: ImportSelection,
) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.import_start(&session, selection)).await
}

/// `documents_import(paths)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn documents_import(core: CoreState<'_>, paths: Vec<String>) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.documents_import(paths)).await
}

/// `job_cancel(job)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn job_cancel(core: CoreState<'_>, job: String) -> ApiResult<()> {
    core.job_cancel(&job);
    Ok(())
}

/// `timeline(query)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn timeline(core: CoreState<'_>, query: UiTimelineQuery) -> ApiResult<UiTimelinePage> {
    blocking(&core, true, move |c| c.timeline(query)).await
}

/// `message_context(guid, mode)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn message_context(
    core: CoreState<'_>,
    guid: String,
    mode: ContextMode,
) -> ApiResult<MessageContext> {
    blocking(&core, true, move |c| c.message_context(&guid, &mode)).await
}

/// `document_get(id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn document_get(core: CoreState<'_>, id: String) -> ApiResult<Document> {
    blocking(&core, true, move |c| c.document_get(&id)).await
}

/// `people()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn people(core: CoreState<'_>) -> ApiResult<People> {
    blocking(&core, true, |c| c.people()).await
}

/// `tags_list()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn tags_list(core: CoreState<'_>) -> ApiResult<Vec<TagInfo>> {
    blocking(&core, true, |c| c.tags_list()).await
}

/// `tags_for(guid)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn tags_for(core: CoreState<'_>, guid: String) -> ApiResult<Vec<String>> {
    blocking(&core, true, move |c| c.tags_for(&guid)).await
}

/// `tag_add(guid, tag)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn tag_add(core: CoreState<'_>, guid: String, tag: String) -> ApiResult<bool> {
    blocking(&core, true, move |c| c.tag_add(&guid, &tag)).await
}

/// `tag_remove(guid, tag)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn tag_remove(core: CoreState<'_>, guid: String, tag: String) -> ApiResult<bool> {
    blocking(&core, true, move |c| c.tag_remove(&guid, &tag)).await
}

/// `note_add(guid, body)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn note_add(core: CoreState<'_>, guid: String, body: String) -> ApiResult<Note> {
    blocking(&core, true, move |c| c.note_add(&guid, &body)).await
}

/// `notes_for(guid)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn notes_for(core: CoreState<'_>, guid: String) -> ApiResult<Vec<Note>> {
    blocking(&core, true, move |c| c.notes_for(&guid)).await
}

/// `document_set_date(id, date)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn document_set_date(
    core: CoreState<'_>,
    id: String,
    date: String,
) -> ApiResult<Document> {
    blocking(&core, true, move |c| c.document_set_date(&id, &date)).await
}

/// `export_preview(spec)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn export_preview(core: CoreState<'_>, spec: ExportSpec) -> ApiResult<ExportPreview> {
    blocking(&core, true, move |c| c.export_preview(&spec)).await
}

/// `export_run(spec)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn export_run(core: CoreState<'_>, spec: ExportSpec) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.export_run(spec)).await
}

/// `vault_verify()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn vault_verify(core: CoreState<'_>) -> ApiResult<UiVerifyReport> {
    blocking(&core, true, |c| c.vault_verify()).await
}

/// `case_wipe(dir, passphrase)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn case_wipe(
    core: CoreState<'_>,
    dir: String,
    passphrase: String,
) -> ApiResult<UiDestroyReport> {
    let passphrase = secret(passphrase);
    blocking(&core, true, move |c| {
        c.case_wipe(&PathBuf::from(dir), &passphrase)
    })
    .await
}

/// `reveal_in_folder(path)`: shows an existing file or folder in Finder / Explorer.
#[tauri::command(rename_all = "snake_case")]
pub async fn reveal_in_folder(core: CoreState<'_>, path: String) -> ApiResult<()> {
    blocking(&core, true, move |_| {
        let path = PathBuf::from(path);
        if !path.exists() {
            return Err(ApiError::not_found(
                "That file or folder is not there any more.",
            ));
        }
        tauri_plugin_opener::reveal_item_in_dir(&path)
            .map_err(|_| ApiError::internal("The folder could not be shown."))
    })
    .await
}

// ------------------------------------------------------------------ assistant

/// `assistant_status()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_status(core: CoreState<'_>) -> ApiResult<AssistantStatus> {
    blocking(&core, true, |c| Ok(c.assistant_status())).await
}

/// `assistant_acknowledge_notice()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_acknowledge_notice(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, true, |c| c.assistant_acknowledge_notice()).await
}

/// `assistant_disable()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_disable(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, true, |c| c.assistant_disable()).await
}

/// `assistant_download(model_id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_download(core: CoreState<'_>, model_id: String) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.assistant_download(&model_id)).await
}

/// `assistant_import_model(path)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_import_model(core: CoreState<'_>, path: String) -> ApiResult<ModelOption> {
    blocking(&core, true, move |c| {
        c.assistant_import_model(&PathBuf::from(path))
    })
    .await
}

/// `assistant_remove_model(model_id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_remove_model(core: CoreState<'_>, model_id: String) -> ApiResult<()> {
    blocking(&core, true, move |c| c.assistant_remove_model(&model_id)).await
}

/// `assistant_set_active(model_id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_set_active(core: CoreState<'_>, model_id: String) -> ApiResult<()> {
    blocking(&core, true, move |c| c.assistant_set_active(&model_id)).await
}

/// `assistant_ask(request)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn assistant_ask(core: CoreState<'_>, request: AskRequest) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.assistant_ask(request)).await
}

// ------------------------------------------------------------------ guided path and overnight

/// `path_skip_documents(skip)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn path_skip_documents(core: CoreState<'_>, skip: bool) -> ApiResult<CasePath> {
    blocking(&core, true, move |c| c.path_skip_documents(skip)).await
}

/// `overnight_plan()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn overnight_plan(core: CoreState<'_>) -> ApiResult<OvernightPlan> {
    blocking(&core, true, |c| c.overnight_plan()).await
}

/// `power_status()`: polled by the before card, so it does not count as activity.
#[tauri::command(rename_all = "snake_case")]
pub async fn power_status(core: CoreState<'_>) -> ApiResult<PowerStatus> {
    blocking(&core, false, |c| Ok(c.power_status())).await
}

/// `overnight_start(fresh)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn overnight_start(core: CoreState<'_>, fresh: bool) -> ApiResult<JobStarted> {
    blocking(&core, true, move |c| c.overnight_start(fresh)).await
}

/// `overnight_pause()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn overnight_pause(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, true, |c| {
        c.overnight_pause();
        Ok(())
    })
    .await
}

/// `overnight_status()`: polled while running, so it does not count as activity.
#[tauri::command(rename_all = "snake_case")]
pub async fn overnight_status(core: CoreState<'_>) -> ApiResult<OvernightStatus> {
    blocking(&core, false, |c| c.overnight_status()).await
}

/// `speed_test_run()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn speed_test_run(core: CoreState<'_>) -> ApiResult<JobStarted> {
    blocking(&core, true, |c| c.speed_test_run()).await
}

/// `review_get()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn review_get(core: CoreState<'_>) -> ApiResult<Option<MorningReview>> {
    blocking(&core, true, |c| c.review_get()).await
}

/// `review_decide(candidate_id, decision)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn review_decide(
    core: CoreState<'_>,
    candidate_id: String,
    decision: PatternDecision,
) -> ApiResult<PatternCandidate> {
    blocking(&core, true, move |c| {
        c.review_decide(&candidate_id, decision)
    })
    .await
}

/// `review_save_copy(dir)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn review_save_copy(core: CoreState<'_>, dir: String) -> ApiResult<String> {
    blocking(&core, true, move |c| c.review_save_copy(&ui_path(&dir))).await
}

/// `patterns_metrics(query)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn patterns_metrics(
    core: CoreState<'_>,
    query: PatternMetricsQuery,
) -> ApiResult<PatternMetrics> {
    blocking(&core, true, move |c| c.patterns_metrics(query)).await
}
