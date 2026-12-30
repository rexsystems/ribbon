use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::TryStreamExt;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{empty, ApiError, ApiResult, AppState, JsonBody, ServerExt};
use crate::filesystem::archive::{self, CompressionLevel};
use crate::filesystem::{FsError, Stat};
use crate::operations::{self, Kind};

#[derive(Deserialize)]
pub struct ContentsQuery {
    #[serde(default)]
    file: String,
    #[serde(default)]
    download: Option<String>,
}

pub async fn get_contents(
    ServerExt(s): ServerExt,
    Query(q): Query<ContentsQuery>,
) -> ApiResult<Response> {
    let p = q.file.trim_start_matches('/').to_string();
    s.fs.is_ignored(&[&p])?;
    let (f, st) = s.fs.file(&p)?;
    if st.info.is_fifo() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Cannot open files of this type.",
        ));
    }
    if st.info.is_dir() {
        return Err(FsError::IsDirectory(p).into());
    }
    let size = st.info.size.max(0) as u64;
    let file = tokio::fs::File::from_std(f);
    use tokio::io::AsyncReadExt;
    let stream = tokio_util::io::ReaderStream::new(file.take(size));
    let mut res = Response::new(Body::from_stream(stream));
    let h = res.headers_mut();
    h.insert(
        "X-Mime-Type",
        HeaderValue::from_str(&st.mime).unwrap_or(HeaderValue::from_static("")),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    if q.download.as_deref().is_some_and(|d| !d.is_empty()) {
        let disp = format!("attachment; filename={}", go_quote(&st.info.name));
        if let Ok(v) = HeaderValue::from_str(&disp) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
    } else {
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
    }
    Ok(res)
}

/// Go's strconv.Quote for header values.
pub fn go_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if !c.is_ascii() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    directory: String,
}

pub async fn list_directory(
    ServerExt(s): ServerExt,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<Stat>>> {
    let fs = s.fs.clone();
    let dir = q.directory.clone();
    let stats = tokio::task::spawn_blocking(move || fs.list_directory(&dir))
        .await
        .map_err(ApiError::internal)??;
    let visible: Vec<Stat> = stats
        .into_iter()
        .filter(|st| {
            let mut p = format!("{}/{}", q.directory.trim_end_matches('/'), st.info.name);
            if st.info.is_dir() {
                p.push('/');
            }
            s.fs.is_ignored(&[&p]).is_ok()
        })
        .collect();
    Ok(Json(visible))
}

#[derive(Deserialize)]
pub struct RenameFile {
    #[serde(default)]
    to: String,
    #[serde(default)]
    from: String,
}

#[derive(Deserialize)]
pub struct RenameBody {
    #[serde(default)]
    root: String,
    #[serde(default)]
    files: Vec<RenameFile>,
}

fn join(root: &str, p: &str) -> String {
    format!("{}/{}", root.trim_end_matches('/'), p)
}

pub async fn rename(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<RenameBody>,
) -> ApiResult<Response> {
    if data.files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "No files to move or rename were provided.",
        ));
    }
    for f in &data.files {
        let from = join(&data.root, &f.from);
        let to = join(&data.root, &f.to);
        s.fs.is_ignored(&[&from, &to])?;
        match s.fs.rename(&from, &to) {
            Ok(()) => {}
            Err(FsError::NotExist) => {
                tracing::warn!(server = %s.id(), from_path = %from, to_path = %to, "failed to rename: source or target does not exist");
            }
            Err(FsError::Exists) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Cannot move or rename file, destination already exists.",
                ))
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct CopyBody {
    #[serde(default)]
    location: String,
    /// Ribbon only: answer right away with the operation's identifier.
    #[serde(default)]
    background: bool,
}

pub async fn copy(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<CopyBody>,
) -> ApiResult<Response> {
    s.fs.is_ignored(&[&data.location])?;
    let fs = s.fs.clone();
    if data.background {
        let (dir, name) = match data.location.trim_end_matches('/').rsplit_once('/') {
            Some((dir, name)) => (format!("/{}", dir.trim_start_matches('/')), name),
            None => ("/".to_string(), data.location.as_str()),
        };
        let files = [name.to_string()];
        let location = data.location.clone();
        let (id, _) = operations::run(
            s.id(),
            Kind::Copy,
            &dir,
            &files,
            move |progress| fs.copy(&location, progress),
            |name| Some(name.clone()),
        );
        return Ok(in_background(&id));
    }
    tokio::task::spawn_blocking(move || fs.copy(&data.location, &Default::default()))
        .await
        .map_err(ApiError::internal)??;
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct DeleteBody {
    #[serde(default)]
    root: String,
    #[serde(default)]
    files: Vec<String>,
}

pub async fn delete(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<DeleteBody>,
) -> ApiResult<Response> {
    if data.files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "No files were specified for deletion.",
        ));
    }
    let paths: Vec<String> = data.files.iter().map(|f| join(&data.root, f)).collect();
    for p in &paths {
        s.fs.is_ignored(&[p])?;
    }
    let fs = s.fs.clone();
    tokio::task::spawn_blocking(move || -> Result<(), FsError> {
        for p in paths {
            fs.delete(&p)?;
        }
        Ok(())
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct WriteQuery {
    #[serde(default)]
    file: String,
}

pub async fn write(
    ServerExt(s): ServerExt,
    Query(q): Query<WriteQuery>,
    req: Request,
) -> ApiResult<Response> {
    let f = format!("/{}", q.file.trim_start_matches('/'));
    s.fs.is_ignored(&[&f])?;
    let Some(len) = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
    else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Missing Content-Length",
        ));
    };
    let stream = req
        .into_body()
        .into_data_stream()
        .map_err(std::io::Error::other);
    let reader = tokio_util::io::StreamReader::new(stream);
    match s.fs.write_async(&f, reader, len, 0o644).await {
        Ok(()) => Ok(empty(StatusCode::NO_CONTENT)),
        Err(FsError::IsDirectory(_)) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Cannot write file, name conflicts with an existing directory by the same name.",
        )),
        Err(e) => Err(e.into()),
    }
}

pub async fn get_pulls(ServerExt(s): ServerExt) -> Json<Value> {
    let d: Vec<Value> = crate::downloader::by_server(s.id())
        .iter()
        .map(|d| d.to_json())
        .collect();
    Json(json!({ "downloads": if d.is_empty() { Value::Null } else { Value::Array(d) } }))
}

#[derive(Deserialize)]
pub struct PullBody {
    #[serde(default)]
    directory: String,
    #[serde(default)]
    root: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    use_header: bool,
    #[serde(default)]
    foreground: bool,
}

pub async fn post_pull(
    ServerExt(s): ServerExt,
    JsonBody(mut data): JsonBody<PullBody>,
) -> ApiResult<Response> {
    if data.url.is_empty() || (data.directory.is_empty() && data.root.is_empty()) {
        return Err(ApiError::bad_json());
    }
    if !data.directory.is_empty() && data.root.is_empty() {
        data.root = data.directory.clone();
    }
    let u = match url::Url::parse(&data.url) {
        Ok(u) => u,
        Err(e) => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("An error occurred while parsing that URL: {e}"),
            ))
        }
    };
    let fs = s.fs.clone();
    tokio::task::spawn_blocking(move || fs.has_space_err(true))
        .await
        .map_err(ApiError::internal)??;
    if crate::downloader::by_server(s.id()).len() >= 3 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "This server has reached its limit of 3 simultaneous remote file downloads at once. Please wait for one to complete before trying again.",
        ));
    }
    let dl = crate::downloader::new(
        &s,
        data.root.clone(),
        u.clone(),
        data.file_name.clone(),
        data.use_header,
    );
    tracing::info!(server = %s.id(), download_id = %dl.id, url = %u, "starting pull of remote file to disk");
    if !data.foreground {
        let id = dl.id.clone();
        let s2 = s.clone();
        tokio::spawn(async move {
            let dlid = dl.id.clone();
            match crate::downloader::execute(dl, s2.clone()).await {
                Ok(()) => {
                    tracing::info!(server = %s2.id(), download_id = %dlid, "completed pull of remote file")
                }
                Err(e) => {
                    if !e.is_download_error() {
                        tracing::error!(server = %s2.id(), download_id = %dlid, error = %e, "failed to pull remote file");
                    }
                }
            }
        });
        return Ok((StatusCode::ACCEPTED, Json(json!({"identifier": id}))).into_response());
    }
    let id = dl.id.clone();
    let path_dl = dl.clone();
    match crate::downloader::execute(dl, s.clone()).await {
        Ok(()) => {}
        Err(e) if e.is_download_error() => {
            let message = if matches!(e, crate::downloader::DownloadError::Failed(_)) {
                tracing::warn!(identifier = %id, error = %e, "failed to download remote file");
                "An error was encountered while trying to download this file. Please try again later."
            } else {
                "The URL or IP address provided could not be resolved to a valid destination."
            };
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(json!({"identifier": id, "message": message})),
            )
                .into_response());
        }
        Err(crate::downloader::DownloadError::Fs(e)) => return Err(e.into()),
        Err(e) => return Err(ApiError::internal(e)),
    }
    let st = s.fs.stat(&path_dl.path())?;
    Ok(Json(st).into_response())
}

pub async fn delete_pull(
    ServerExt(s): ServerExt,
    Path((_, download)): Path<(String, String)>,
) -> StatusCode {
    if let Some(dl) = crate::downloader::by_id(&download) {
        if dl.server == s.id() {
            dl.cancel();
        }
    }
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
pub struct CreateDirBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
}

pub async fn create_directory(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<CreateDirBody>,
) -> ApiResult<Response> {
    s.fs.is_ignored(&[&join(&data.path, &data.name)])?;
    match s.fs.create_directory(&data.name, &data.path) {
        Ok(()) => Ok(empty(StatusCode::NO_CONTENT)),
        Err(FsError::NotDirectory) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Part of the path being created is not a directory (ENOTDIR).",
        )),
        Err(e) => Err(e.into()),
    }
}

fn operations_of(server: &str, files: bool) -> Json<Value> {
    let ops: Vec<Value> = operations::by_server(server)
        .iter()
        .filter(|o| o.kind.of_files() == files)
        .map(|o| o.to_json())
        .collect();
    Json(json!({ "operations": ops }))
}

/// What is being compressed, extracted, downloaded or copied, and how far it is
/// (Ribbon only).
pub async fn get_operations(ServerExt(s): ServerExt) -> Json<Value> {
    operations_of(s.id(), true)
}

/// How far backups, a restore and a move to another node are (Ribbon only).
pub async fn get_progress(ServerExt(s): ServerExt) -> Json<Value> {
    operations_of(s.id(), false)
}

fn in_background(id: &str) -> Response {
    (StatusCode::ACCEPTED, Json(json!({ "identifier": id }))).into_response()
}

#[derive(Deserialize)]
pub struct CompressBody {
    #[serde(default)]
    root: String,
    #[serde(default)]
    files: Vec<String>,
    /// Ribbon only: answer right away with the operation's identifier.
    #[serde(default)]
    background: bool,
}

pub async fn compress(
    State(state): State<AppState>,
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<CompressBody>,
) -> ApiResult<Response> {
    if data.files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "No files were passed through to be compressed.",
        ));
    }
    let fs = s.fs.clone();
    let has_space = tokio::task::spawn_blocking(move || fs.has_space_available(true))
        .await
        .unwrap_or(true);
    if !has_space {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "This server does not have enough available disk space to generate a compressed archive.",
        ));
    }
    let level =
        CompressionLevel::from_config(&state.app.config.get().system.backups.compression_level);
    let fs = s.fs.clone();
    let (root, files) = (data.root.clone(), data.files.clone());
    let (id, work) = operations::run(
        s.id(),
        Kind::Compress,
        &data.root,
        &data.files,
        move |progress| archive::compress_files(&fs, &root, &files, level, progress),
        |info| Some(info.name.clone()),
    );
    if data.background {
        return Ok(in_background(&id));
    }
    let info = work.await.map_err(ApiError::internal)??;
    Ok(Json(Stat {
        info,
        mime: "application/tar+gzip".into(),
    })
    .into_response())
}

#[derive(Deserialize)]
pub struct DecompressBody {
    #[serde(default)]
    root: String,
    #[serde(default)]
    file: String,
    /// Ribbon only: answer right away with the operation's identifier.
    #[serde(default)]
    background: bool,
}

pub async fn decompress(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<DecompressBody>,
) -> ApiResult<Response> {
    let fs = s.fs.clone();
    let server = s.id().to_string();
    let (root, file) = (data.root.clone(), data.file.clone());
    let (id, work) = operations::run(
        s.id(),
        Kind::Decompress,
        &data.root,
        &[data.file],
        move |progress| {
            archive::space_available_for_decompression(&fs, &root, &file, progress)?;
            tracing::info!(server = %server, root_path = %root, file = %file, "starting file decompression");
            archive::decompress_file(&fs, &root, &file, progress)
        },
        |_| None,
    );
    if data.background {
        return Ok(in_background(&id));
    }
    let res = work.await.map_err(ApiError::internal)?;
    match res {
        Ok(()) => Ok(empty(StatusCode::NO_CONTENT)),
        Err(FsError::Io(e)) if e.raw_os_error() == Some(libc::ETXTBSY) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            operations::FILES_IN_USE,
        )),
        Err(FsError::UnknownArchive) => {
            tracing::warn!(server = %s.id(), "failed to decompress file: unknown archive format");
            Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "The archive provided is in a format Wings does not understand.",
            ))
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
pub struct ChmodFile {
    #[serde(default)]
    file: String,
    #[serde(default)]
    mode: String,
}

#[derive(Deserialize)]
pub struct ChmodBody {
    #[serde(default)]
    root: String,
    #[serde(default)]
    files: Vec<ChmodFile>,
}

pub async fn chmod(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<ChmodBody>,
) -> ApiResult<Response> {
    if data.files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "No files to chmod were provided.",
        ));
    }
    for f in &data.files {
        s.fs.is_ignored(&[&join(&data.root, &f.file)])?;
    }
    for f in &data.files {
        let Ok(mode) = u32::from_str_radix(&f.mode, 8) else {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "Invalid file mode."));
        };
        match s.fs.chmod(&join(&data.root, &f.file), mode) {
            Ok(()) | Err(FsError::NotExist) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

// ------------------------------------------------- trash and search (Ribbon only)

/// Runs filesystem work off the async threads.
async fn blocking<T, F>(work: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, FsError> + Send + 'static,
{
    let res = tokio::task::spawn_blocking(work).await;
    Ok(res.map_err(ApiError::internal)??)
}

pub async fn get_trash(ServerExt(s): ServerExt) -> ApiResult<Json<Value>> {
    let fs = s.fs.clone();
    let entries = blocking(move || {
        let mut entries = fs.trash_entries();
        entries.retain(|e| {
            let slash = if e.directory { "/" } else { "" };
            fs.is_ignored(&[&format!("{}{slash}", e.path)]).is_ok()
        });
        entries.reverse();
        Ok(entries)
    })
    .await?;
    Ok(Json(json!({
        "entries": entries,
        "size": s.fs.trash_size(),
        "days": crate::filesystem::trash::KEEP_DAYS,
    })))
}

/// Takes what `delete` takes, but keeps the files for a week.
pub async fn post_trash(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<DeleteBody>,
) -> ApiResult<Response> {
    if data.files.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "No files were specified for deletion.",
        ));
    }
    let paths: Vec<String> = data.files.iter().map(|f| join(&data.root, f)).collect();
    for p in &paths {
        s.fs.is_ignored(&[p])?;
    }
    let fs = s.fs.clone();
    blocking(move || {
        for p in paths {
            fs.trash(&p)?;
        }
        Ok(())
    })
    .await?;
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct TrashBody {
    #[serde(default)]
    entries: Vec<String>,
    #[serde(default)]
    all: bool,
}

pub async fn restore_trash(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<TrashBody>,
) -> ApiResult<Json<Value>> {
    let fs = s.fs.clone();
    let restored = blocking(move || {
        let ids = data.entries.iter();
        ids.map(|id| fs.restore_from_trash(id))
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    Ok(Json(json!({ "restored": restored })))
}

pub async fn delete_trash(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<TrashBody>,
) -> ApiResult<Response> {
    let fs = s.fs.clone();
    blocking(move || fs.empty_trash((!data.all).then_some(&data.entries[..]))).await?;
    Ok(empty(StatusCode::NO_CONTENT))
}

#[derive(Deserialize)]
pub struct SearchBody {
    #[serde(default)]
    directory: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    case_sensitive: bool,
    #[serde(default)]
    text: bool,
}

/// Servers with a search running: one at a time each.
static SEARCHING: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
/// And only so many on the whole node.
static SEARCHES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

struct Searching(String);

impl Searching {
    fn begin(server: &str) -> Option<Self> {
        let mut list = SEARCHING.lock();
        if list.iter().any(|s| s == server) {
            return None;
        }
        list.push(server.to_string());
        Some(Self(server.to_string()))
    }
}

impl Drop for Searching {
    fn drop(&mut self) {
        SEARCHING.lock().retain(|s| *s != self.0);
    }
}

/// Stops the search when nobody waits for its answer any more.
struct StopOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub async fn search(
    ServerExt(s): ServerExt,
    JsonBody(data): JsonBody<SearchBody>,
) -> ApiResult<Json<Value>> {
    use crate::filesystem::search;
    if data.query.is_empty() || data.query.chars().count() > search::MAX_QUERY {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Search for 1 to {} characters.", search::MAX_QUERY),
        ));
    }
    let busy = |why: &str| ApiError::new(StatusCode::CONFLICT, why);
    // A new search follows right after one that was given up.
    let mut mine = Searching::begin(s.id());
    for _ in 0..20 {
        if mine.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        mine = Searching::begin(s.id());
    }
    let mine = mine.ok_or_else(|| busy("Another search is running on this server."))?;
    let permit = SEARCHES
        .try_acquire()
        .map_err(|_| busy("The node is busy with other searches. Try again in a moment."))?;
    let stop = StopOnDrop(Default::default());
    let (fs, cancel) = (s.fs.clone(), stop.0.clone());
    let found = blocking(move || {
        let _held = (mine, permit);
        let what = search::Search {
            directory: &data.directory,
            query: &data.query,
            case_sensitive: data.case_sensitive,
            text: data.text,
        };
        search::search(&fs, &what, &cancel)
    })
    .await?;
    Ok(Json(
        serde_json::to_value(found).map_err(ApiError::internal)?,
    ))
}
