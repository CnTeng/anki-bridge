use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use onedict_server_core::{
    ApiError, CreateNoteRequest, NoteResponse, NotetypeSchema11, UpdateNoteRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::auth::SharedHandle;
use crate::{ApiJson, ApiPath as Path, ApiQuery as Query};

pub(crate) fn router() -> Router {
    Router::new()
        .route("/v1/decks", get(decks).post(create_deck))
        .route("/v1/decks/{id}", delete(delete_deck))
        .route("/v1/notetypes", get(notetypes).post(create_notetype))
        .route(
            "/v1/notetypes/{id}",
            get(notetype).put(update_notetype).delete(delete_notetype),
        )
        .route("/v1/notes", get(search).post(add_note))
        .route(
            "/v1/notes/{id}",
            get(note).patch(update_note).delete(delete_note),
        )
        .route("/v1/cards/{id}", get(card))
        .route("/v1/insights", get(insights))
        .route("/v1/memory", get(memory))
        .route("/v1/lookups", get(list_lookups).post(record_lookup))
        .route("/v1/lookups/{word}", delete(delete_lookup))
        .route("/v1/settings", get(get_settings).put(put_settings))
        .route("/v1/media", post(add_media))
        .route("/v1/media/check", get(check_media))
        .route("/v1/media/files/{filename}", get(read_media))
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
}

async fn notetypes(Extension(core): Extension<SharedHandle>) -> Result<Json<Value>, ApiError> {
    core.read(|engine| engine.notetypes()).await.map(Json)
}

async fn notetype(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<Json<NotetypeSchema11>, ApiError> {
    core.read(move |engine| engine.notetype(id)).await.map(Json)
}

async fn create_notetype(
    Extension(core): Extension<SharedHandle>,
    ApiJson(request): ApiJson<NotetypeSchema11>,
) -> Result<(StatusCode, Json<NotetypeSchema11>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(
            core.write(move |engine| engine.create_notetype(request))
                .await?,
        ),
    ))
}

async fn update_notetype(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
    ApiJson(request): ApiJson<NotetypeSchema11>,
) -> Result<Json<NotetypeSchema11>, ApiError> {
    core.write(move |engine| engine.update_notetype(id, request))
        .await
        .map(Json)
}

async fn delete_notetype(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    core.write(move |engine| engine.delete_notetype(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decks(Extension(core): Extension<SharedHandle>) -> Result<Json<Value>, ApiError> {
    core.read(|engine| engine.decks()).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateDeckRequest {
    name: String,
}
async fn create_deck(
    Extension(core): Extension<SharedHandle>,
    ApiJson(request): ApiJson<CreateDeckRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(
            core.write(move |engine| engine.create_deck(request.name))
                .await?,
        ),
    ))
}

async fn delete_deck(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    core.write(move |engine| engine.delete_deck(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SearchNotesQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}
fn default_limit() -> usize {
    100
}

async fn search(
    Extension(core): Extension<SharedHandle>,
    Query(query): Query<SearchNotesQuery>,
) -> Result<Json<Value>, ApiError> {
    core.read(move |engine| engine.search(query.q, query.offset, query.limit))
        .await
        .map(Json)
}

async fn note(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<Json<NoteResponse>, ApiError> {
    core.read(move |engine| engine.note(id)).await.map(Json)
}

async fn add_note(
    Extension(core): Extension<SharedHandle>,
    ApiJson(request): ApiJson<CreateNoteRequest>,
) -> Result<(StatusCode, Json<NoteResponse>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(core.write(move |engine| engine.add_note(request)).await?),
    ))
}

async fn update_note(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
    ApiJson(request): ApiJson<UpdateNoteRequest>,
) -> Result<Json<NoteResponse>, ApiError> {
    core.write(move |engine| engine.update_note(id, request))
        .await
        .map(Json)
}

async fn delete_note(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    core.write(move |engine| engine.delete_note(id))
        .await
        .map(Json)
}

async fn card(
    Extension(core): Extension<SharedHandle>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    core.read(move |engine| engine.card(id)).await.map(Json)
}

#[derive(Deserialize)]
struct MemoryQuery {
    #[serde(default)]
    word: String,
}
async fn memory(
    Extension(core): Extension<SharedHandle>,
    Query(query): Query<MemoryQuery>,
) -> Result<Json<Value>, ApiError> {
    let word = query.word;
    let count_word = word.clone();
    let mut result = core.read(move |engine| engine.word_memory(word)).await?;
    let lookup_count = core.lookup_count(count_word).await?;
    if let Some(obj) = result.as_object_mut() {
        obj.insert("lookup_count".into(), Value::from(lookup_count));
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
struct InsightsQuery {
    year: Option<i32>,
}
async fn insights(
    Extension(core): Extension<SharedHandle>,
    Query(query): Query<InsightsQuery>,
) -> Result<Json<Value>, ApiError> {
    core.read(move |engine| engine.insights(query.year))
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct ListLookupsQuery {
    #[serde(default = "default_limit")]
    limit: usize,
    in_anki: Option<bool>,
}
async fn list_lookups(
    Extension(core): Extension<SharedHandle>,
    Query(query): Query<ListLookupsQuery>,
) -> Result<Json<Value>, ApiError> {
    core.list_lookups(query.limit, query.in_anki)
        .await
        .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordLookupRequest {
    word: String,
    #[serde(default)]
    context: String,
}
async fn record_lookup(
    Extension(core): Extension<SharedHandle>,
    ApiJson(request): ApiJson<RecordLookupRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let word = request.word.trim().to_owned();
    let (created, count) = core.record_lookup(request.word, request.context).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(serde_json::json!({ "word": word, "count": count })),
    ))
}

async fn delete_lookup(
    Extension(core): Extension<SharedHandle>,
    Path(word): Path<String>,
) -> Result<StatusCode, ApiError> {
    core.delete_lookup(word).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutSettingsRequest {
    settings: Value,
}
async fn get_settings(Extension(core): Extension<SharedHandle>) -> Result<Json<Value>, ApiError> {
    core.get_settings().await.map(Json)
}
async fn put_settings(
    Extension(core): Extension<SharedHandle>,
    ApiJson(request): ApiJson<PutSettingsRequest>,
) -> Result<Json<Value>, ApiError> {
    core.put_settings(request.settings).await.map(Json)
}

#[derive(Deserialize)]
struct UploadMediaQuery {
    filename: String,
}
async fn add_media(
    Extension(core): Extension<SharedHandle>,
    Query(query): Query<UploadMediaQuery>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let result = core.add_media(query.filename, body.to_vec()).await?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn read_media(
    Extension(core): Extension<SharedHandle>,
    Path(filename): Path<String>,
) -> Result<Vec<u8>, ApiError> {
    core.read_media(filename).await
}

async fn check_media(Extension(core): Extension<SharedHandle>) -> Result<Json<Value>, ApiError> {
    core.check_media().await.map(Json)
}
