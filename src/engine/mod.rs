//! Motor de descargas: la cola, un hilo por trabajo activo y la cola guardada en `queue.json`.
//!
//! La interfaz lee la cola con [`Engine::read`] y la cambia con los métodos de [`Engine`]; los
//! hilos de trabajo actualizan el mismo estado y avisan a la interfaz para que se repinte.

pub mod job;
pub mod ytdlp;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub use job::{DownloadOptions, Job, JobError, JobId, JobState, Meta, Progress};
use ytdlp::{Line, ToolPaths};

use crate::links::{LinkKind, YoutubeLink};
use crate::platform::{self, ProcessGroup};
use crate::tools::{Tool, ToolManager};

/// Descargas terminadas que se recuerdan en la pestaña Completados.
const KEEP_DONE: usize = 500;
/// Restos de descargas interrumpidas que se borran al arrancar.
const STALE_TEMP: Duration = Duration::from_secs(3 * 24 * 3600);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AddResult {
    pub added: usize,
    pub duplicates: usize,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    next_id: JobId,
    jobs: Vec<Job>,
}

struct Queue {
    jobs: Vec<Job>,
    next_id: JobId,
    max_concurrent: usize,
    /// Mensajes para la interfaz (p. ej. el resultado de leer una lista).
    notices: Vec<String>,
}

impl Queue {
    fn get_mut(&mut self, id: JobId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    fn new_id(&mut self) -> JobId {
        self.next_id += 1;
        self.next_id
    }

    /// ¿Hay ya un trabajo pendiente o en curso con este vídeo o esta lista?
    fn has_pending(&self, url: &str, video_id: &str) -> bool {
        self.jobs.iter().any(|j| {
            !j.state.is_finished() && (j.url == url || (!video_id.is_empty() && j.video_id == video_id))
        })
    }
}

struct Inner {
    queue: Mutex<Queue>,
    running: Mutex<HashMap<JobId, Arc<ProcessGroup>>>,
    save_lock: Mutex<()>,
    tools: ToolManager,
    queue_file: PathBuf,
    temp_dir: PathBuf,
    on_change: Box<dyn Fn(Duration) + Send + Sync>,
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// `on_change(d)` pide repintar dentro de `d` (cero: ya).
    pub fn new(
        queue_file: PathBuf,
        temp_dir: PathBuf,
        tools: ToolManager,
        max_concurrent: u8,
        on_change: impl Fn(Duration) + Send + Sync + 'static,
    ) -> Self {
        let saved = load(&queue_file);
        let mut jobs = saved.jobs;
        let mut resumed = 0;
        for job in &mut jobs {
            if job.state.is_active() {
                job.state = JobState::Queued;
                resumed += 1;
            }
        }
        if resumed > 0 {
            tracing::info!(resumed, "se reanudan descargas interrumpidas");
        }
        let next_id = jobs.iter().map(|j| j.id).max().unwrap_or(0).max(saved.next_id);
        clean_stale_temp(&temp_dir);

        let engine = Self {
            inner: Arc::new(Inner {
                queue: Mutex::new(Queue { jobs, next_id, max_concurrent: max_concurrent.max(1) as usize, notices: Vec::new() }),
                running: Mutex::new(HashMap::new()),
                save_lock: Mutex::new(()),
                tools,
                queue_file,
                temp_dir,
                on_change: Box::new(on_change),
            }),
        };
        engine.pump();
        engine
    }

    /// Lee la cola. No llames a otros métodos del motor dentro de `f`: el bloqueo no es reentrante.
    pub fn read<R>(&self, f: impl FnOnce(&[Job]) -> R) -> R {
        f(&self.inner.lock().jobs)
    }

    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().notices)
    }

    /// Las herramientas que necesita una descarga; `None` mientras falte yt-dlp o ffmpeg.
    pub fn tools_ready(&self) -> bool {
        self.inner.tool_paths().is_some()
    }

    pub fn add(&self, links: &[YoutubeLink], options: &DownloadOptions) -> AddResult {
        let mut result = AddResult::default();
        {
            let mut q = self.inner.lock();
            for link in links {
                let video_id = if link.kind == LinkKind::Video { link.id.as_str() } else { "" };
                if q.has_pending(&link.url, video_id) {
                    result.duplicates += 1;
                    continue;
                }
                let id = q.new_id();
                q.jobs.push(Job {
                    id,
                    kind: link.kind,
                    url: link.url.clone(),
                    video_id: video_id.to_string(),
                    meta: Meta::default(),
                    playlist: None,
                    options: options.clone(),
                    state: JobState::Queued,
                    output: None,
                    error: None,
                    added_at: unix_now(),
                    finished_at: None,
                    progress: Progress::default(),
                });
                result.added += 1;
            }
        }
        if result.added > 0 {
            self.inner.changed(true);
            self.pump();
        }
        result
    }

    /// Cancela un trabajo en cola o en curso. Lo que yt-dlp había bajado se borra.
    pub fn cancel(&self, id: JobId) {
        self.cancel_where(|j| j.id == id);
    }

    pub fn cancel_all(&self) {
        self.cancel_where(|_| true);
    }

    /// Cancela de una vez todos los trabajos que cumplan `pred`: si se cancelaran uno a uno,
    /// cada hueco libre arrancaría el siguiente de la cola.
    fn cancel_where(&self, pred: impl Fn(&Job) -> bool) {
        let mut active = Vec::new();
        let mut count = 0;
        {
            let mut q = self.inner.lock();
            for job in q.jobs.iter_mut().filter(|j| !j.state.is_finished() && pred(j)) {
                if job.state.is_active() {
                    active.push(job.id);
                }
                job.state = JobState::Canceled;
                job.finished_at = Some(unix_now());
                job.progress = Progress::default();
                count += 1;
            }
        }
        if count == 0 {
            return;
        }
        {
            let running = self.inner.running.lock().unwrap_or_else(|e| e.into_inner());
            for id in &active {
                if let Some(group) = running.get(id) {
                    group.kill();
                }
            }
        }
        tracing::info!(count, active = active.len(), "trabajos cancelados");
        self.inner.changed(true);
        self.pump();
    }

    /// Vuelve a poner en cola un trabajo fallido o cancelado.
    pub fn retry(&self, id: JobId) {
        self.retry_where(|j| j.id == id);
    }

    pub fn retry_failed(&self) {
        self.retry_where(|j| j.state == JobState::Failed);
    }

    fn retry_where(&self, pred: impl Fn(&Job) -> bool) {
        let mut count = 0;
        {
            let mut q = self.inner.lock();
            for job in q.jobs.iter_mut().filter(|j| matches!(j.state, JobState::Failed | JobState::Canceled) && pred(j)) {
                job.state = JobState::Queued;
                job.error = None;
                job.finished_at = None;
                job.progress = Progress::default();
                count += 1;
            }
        }
        if count > 0 {
            self.inner.changed(true);
            self.pump();
        }
    }

    /// Quita un trabajo de la lista (si está en curso, primero lo cancela).
    pub fn remove(&self, id: JobId) {
        self.cancel(id);
        self.inner.lock().jobs.retain(|j| j.id != id);
        self.inner.changed(true);
    }

    /// Quita de la lista los trabajos terminados en alguno de estos estados.
    pub fn clear(&self, states: &[JobState]) {
        self.inner.lock().jobs.retain(|j| !states.contains(&j.state));
        self.inner.changed(true);
    }

    pub fn set_max_concurrent(&self, n: u8) {
        self.inner.lock().max_concurrent = n.clamp(1, 5) as usize;
        self.pump();
    }

    /// Arranca trabajos en cola mientras haya hueco. Se puede llamar a menudo: si no hay nada
    /// que hacer, no hace nada.
    pub fn pump(&self) {
        let Some(tools) = self.inner.tool_paths() else { return };
        let mut q = self.inner.lock();
        let mut active = q.jobs.iter().filter(|j| j.state.is_active()).count();
        let mut started = 0;
        while active < q.max_concurrent {
            let Some(job) = q.jobs.iter_mut().find(|j| j.state == JobState::Queued) else { break };
            job.state = if job.kind == LinkKind::Video { JobState::Starting } else { JobState::Expanding };
            job.progress = Progress::default();
            let job = job.clone();
            active += 1;
            started += 1;
            let inner = self.inner.clone();
            let tools = tools.clone();
            let spawned = std::thread::Builder::new().name(format!("job-{}", job.id)).spawn(move || inner.run(job, tools));
            if let Err(e) = spawned {
                tracing::error!("no se pudo crear el hilo de descarga: {e}");
                break;
            }
        }
        drop(q);
        // Solo se avisa si ha cambiado algo: la interfaz llama a esto en cada fotograma.
        if started > 0 {
            (self.inner.on_change)(Duration::ZERO);
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        // Si un hilo de trabajo entró en pánico con el bloqueo, la cola sigue siendo válida.
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tool_paths(&self) -> Option<ToolPaths> {
        let yt_dlp = self.tools.exe(Tool::YtDlp)?;
        let ffmpeg_dir = self.tools.exe(Tool::Ffmpeg)?.parent()?.to_path_buf();
        let deno = self.tools.exe(Tool::Deno);
        // Sin Deno YouTube da menos formatos: si se está descargando, se espera a que llegue. Si
        // no se pudo descargar, se sigue sin él.
        if deno.is_none() && self.tools.state().busy {
            return None;
        }
        Some(ToolPaths { yt_dlp, ffmpeg_dir: Some(ffmpeg_dir), deno })
    }

    /// Avisa a la interfaz; con `persist`, además guarda la cola.
    fn changed(&self, persist: bool) {
        if persist {
            self.save();
        }
        (self.on_change)(Duration::ZERO);
    }

    fn save(&self) {
        let json = {
            let q = self.lock();
            // Solo se guardan las KEEP_DONE descargas terminadas más recientes.
            let mut done: Vec<_> = q.jobs.iter().filter(|j| j.state == JobState::Done).map(|j| (j.finished_at, j.id)).collect();
            done.sort_unstable_by(|a, b| b.cmp(a));
            let dropped: std::collections::HashSet<JobId> = done.iter().skip(KEEP_DONE).map(|(_, id)| *id).collect();
            let jobs: Vec<&Job> = q.jobs.iter().filter(|j| !dropped.contains(&j.id)).collect();
            serde_json::to_string(&serde_json::json!({ "next_id": q.next_id, "jobs": jobs }))
        };
        let _guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let result = json.map_err(anyhow::Error::from).and_then(|json| {
            if let Some(dir) = self.queue_file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.queue_file.with_extension("json.tmp");
            std::fs::write(&tmp, json)?;
            std::fs::rename(&tmp, &self.queue_file)?;
            Ok(())
        });
        if let Err(e) = result {
            tracing::error!("no se pudo guardar la cola: {e:#}");
        }
    }

    fn is_active(&self, id: JobId) -> bool {
        self.lock().jobs.iter().any(|j| j.id == id && j.state.is_active())
    }

    /// Cambia un trabajo solo si sigue activo (si se canceló mientras tanto, no se toca).
    fn update_active(&self, id: JobId, f: impl FnOnce(&mut Job)) -> bool {
        let mut q = self.lock();
        match q.get_mut(id) {
            Some(job) if job.state.is_active() => {
                f(job);
                true
            }
            _ => false,
        }
    }

    fn run(self: Arc<Self>, job: Job, tools: ToolPaths) {
        let id = job.id;
        let started = std::time::Instant::now();
        tracing::info!(id, url = %job.url, kind = ?job.kind, "empieza");
        match job.kind {
            LinkKind::Video => {
                let result = self.download(&job, &tools);
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                let _ = std::fs::remove_dir_all(self.temp_dir.join(id.to_string()));
                self.update_active(id, |job| {
                    job.finished_at = Some(unix_now());
                    job.progress = Progress::default();
                    match result {
                        Ok(path) => {
                            tracing::info!(id, secs = started.elapsed().as_secs_f32(), file = %path.display(), "terminada");
                            job.state = JobState::Done;
                            job.output = Some(path);
                        }
                        Err(error) => {
                            tracing::warn!(id, detail = %error.detail, "falló");
                            job.state = JobState::Failed;
                            job.error = Some(error);
                        }
                    }
                });
            }
            LinkKind::Playlist | LinkKind::Channel => {
                let result = self.expand(&job, &tools);
                self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                if let Err(error) = result {
                    tracing::warn!(id, detail = %error.detail, "no se pudo leer la lista");
                    self.update_active(id, |job| {
                        job.state = JobState::Failed;
                        job.finished_at = Some(unix_now());
                        job.error = Some(error);
                    });
                }
            }
        }
        self.changed(true);
        Engine { inner: self }.pump();
    }

    /// Lanza yt-dlp, lo registra para poder cancelarlo y reparte sus líneas de salida.
    fn spawn(&self, id: JobId, args: Vec<std::ffi::OsString>, tools: &ToolPaths) -> Result<std::process::Child, JobError> {
        if !self.is_active(id) {
            return Err(JobError { summary: "Cancelado.".into(), detail: String::new() });
        }
        let mut cmd = Command::new(&tools.yt_dlp);
        cmd.args(args);
        let (child, group) = platform::spawn_hidden(&mut cmd)
            .map_err(|e| JobError { summary: "No se pudo ejecutar yt-dlp.".into(), detail: format!("{e:#}") })?;
        let group = Arc::new(group);
        self.running.lock().unwrap_or_else(|e| e.into_inner()).insert(id, group.clone());
        // Si se canceló mientras arrancaba, se termina ya.
        if !self.is_active(id) {
            group.kill();
        }
        Ok(child)
    }

    fn download(&self, job: &Job, tools: &ToolPaths) -> Result<PathBuf, JobError> {
        let id = job.id;
        std::fs::create_dir_all(&job.options.output_dir).map_err(|e| JobError {
            summary: "No se puede crear la carpeta de destino.".into(),
            detail: format!("{}: {e}", job.options.output_dir.display()),
        })?;
        let temp = self.temp_dir.join(id.to_string());
        let args = ytdlp::download_args(&job.url, &job.options, tools, &temp);
        let mut child = self.spawn(id, args, tools)?;

        let stdout = child.stdout.take().expect("stdout capturado");
        let stderr = child.stderr.take().expect("stderr capturado");
        // stdout trae el progreso de descarga; stderr el de posprocesado y los errores.
        let (errors, tail, output) = std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let mut errors = Vec::new();
                let mut tail = Vec::new();
                let mut output = None;
                for line in lines(stderr) {
                    self.handle_line(id, &line, &mut errors, &mut tail, &mut output);
                }
                (errors, tail, output)
            });
            let mut errors = Vec::new();
            let mut tail = Vec::new();
            let mut output = None;
            for line in lines(stdout) {
                self.handle_line(id, &line, &mut errors, &mut tail, &mut output);
            }
            if let Ok((e, t, o)) = reader.join() {
                errors.extend(e);
                tail.extend(t);
                output = output.or(o);
            }
            (errors, tail, output)
        });
        let status = child.wait();

        match (status, output) {
            (Ok(status), Some(path)) if status.success() => Ok(path),
            (Ok(status), _) => Err(failure(&errors, &tail, Some(status))),
            (Err(e), _) => Err(JobError { summary: "yt-dlp terminó de forma inesperada.".into(), detail: e.to_string() }),
        }
    }

    fn handle_line(&self, id: JobId, raw: &str, errors: &mut Vec<String>, tail: &mut Vec<String>, output: &mut Option<PathBuf>) {
        match ytdlp::parse_line(raw) {
            Line::Progress { downloaded, total, speed, eta, finished } => {
                self.update_active(id, |job| {
                    if job.state != JobState::Processing {
                        job.state = JobState::Downloading;
                    }
                    let p = &mut job.progress;
                    p.total = total.or(p.total);
                    p.downloaded = if finished { p.total.unwrap_or(downloaded) } else { downloaded };
                    p.speed = speed;
                    p.eta = eta;
                });
                // Varias líneas por segundo: basta con repintar cada ~100 ms.
                (self.on_change)(Duration::from_millis(100));
            }
            Line::Post { processor, finished } => {
                if !finished {
                    self.update_active(id, |job| {
                        job.state = JobState::Processing;
                        job.progress.stage = Some(processor);
                    });
                    (self.on_change)(Duration::ZERO);
                }
            }
            Line::Meta(meta) => {
                self.update_active(id, |job| {
                    job.meta.title = meta.title.or(job.meta.title.take());
                    job.meta.channel = meta.channel.or(job.meta.channel.take());
                    job.meta.duration = meta.duration.or(job.meta.duration);
                });
                (self.on_change)(Duration::ZERO);
            }
            Line::Done(path) => *output = Some(path),
            Line::Error(message) => errors.push(message),
            Line::Warning(message) => tracing::debug!(id, "yt-dlp: {message}"),
            Line::Other => {
                let line = raw.trim();
                if !line.is_empty() {
                    if tail.len() == 20 {
                        tail.remove(0);
                    }
                    tail.push(line.to_string());
                }
            }
        }
    }

    /// Lee una lista o un canal y la sustituye en la cola por un trabajo por vídeo.
    fn expand(&self, job: &Job, tools: &ToolPaths) -> Result<(), JobError> {
        let url = if job.kind == LinkKind::Channel { channel_videos_url(&job.url) } else { job.url.clone() };
        let mut child = self.spawn(job.id, ytdlp::playlist_args(&url, tools), tools)?;
        let mut stdout = child.stdout.take().expect("stdout capturado");
        let stderr = child.stderr.take().expect("stderr capturado");
        let (json, err_text) = std::thread::scope(|s| {
            let reader = s.spawn(move || {
                let mut text = String::new();
                let _ = BufReader::new(stderr).read_to_string(&mut text);
                text
            });
            let mut json = String::new();
            let _ = stdout.read_to_string(&mut json);
            (json, reader.join().unwrap_or_default())
        });
        let status = child.wait().ok();
        if !status.is_some_and(|s| s.success()) {
            let errors: Vec<String> = err_text
                .lines()
                .filter_map(|l| match ytdlp::parse_line(l) {
                    Line::Error(e) => Some(e),
                    _ => None,
                })
                .collect();
            let tail: Vec<String> = err_text.lines().map(str::to_string).collect();
            return Err(failure(&errors, &tail, status));
        }
        let playlist = ytdlp::parse_playlist(&json)
            .map_err(|e| JobError { summary: "No se entendió la respuesta de yt-dlp.".into(), detail: e.to_string() })?;
        if playlist.entries.is_empty() {
            return Err(JobError {
                summary: "La lista está vacía o no se puede ver.".into(),
                detail: format!("{} vídeos privados o borrados", playlist.skipped),
            });
        }

        let mut q = self.lock();
        let Some(index) = q.jobs.iter().position(|j| j.id == job.id && j.state == JobState::Expanding) else {
            return Ok(()); // Cancelada mientras se leía.
        };
        let name = playlist.title.clone();
        let mut new_jobs = Vec::new();
        let mut duplicates = 0;
        for entry in playlist.entries {
            if q.has_pending(&entry.url, &entry.id) || new_jobs.iter().any(|j: &Job| j.video_id == entry.id) {
                duplicates += 1;
                continue;
            }
            let id = q.new_id();
            new_jobs.push(Job {
                id,
                kind: LinkKind::Video,
                url: entry.url,
                video_id: entry.id,
                meta: entry.meta,
                playlist: name.clone(),
                options: job.options.clone(),
                state: JobState::Queued,
                output: None,
                error: None,
                added_at: unix_now(),
                finished_at: None,
                progress: Progress::default(),
            });
        }
        let added = new_jobs.len();
        q.jobs.splice(index..=index, new_jobs);
        let mut notice = format!("{} «{}»: ", job.kind.label(), name.as_deref().unwrap_or(&job.url));
        notice.push_str(&match added {
            1 => "1 vídeo añadido".to_string(),
            n => format!("{n} vídeos añadidos"),
        });
        if duplicates > 0 {
            notice.push_str(&format!(", {duplicates} ya estaban en la cola"));
        }
        if playlist.skipped > 0 {
            notice.push_str(&format!(", {} privados o borrados", playlist.skipped));
        }
        notice.push('.');
        tracing::info!(id = job.id, added, duplicates, skipped = playlist.skipped, "lista expandida");
        q.notices.push(notice);
        Ok(())
    }
}

fn lines(reader: impl Read) -> impl Iterator<Item = String> {
    // `lines()` de std se para en el primer byte no UTF-8; así se tolera.
    BufReader::new(reader).split(b'\n').map_while(Result::ok).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn failure(errors: &[String], tail: &[String], status: Option<ExitStatus>) -> JobError {
    let detail = if !errors.is_empty() {
        errors.join("\n")
    } else if !tail.is_empty() {
        tail.join("\n")
    } else {
        match status.and_then(|s| s.code()) {
            Some(1) => "yt-dlp terminó con un error sin mensaje".to_string(),
            // TerminateJobObject usa 1; cualquier otro código suele ser un cierre inesperado.
            Some(code) => format!("yt-dlp terminó con el código {code:#x}"),
            None => "yt-dlp terminó sin crear el archivo".to_string(),
        }
    };
    JobError { summary: ytdlp::friendly_error(&detail), detail }
}

/// Un canal sin pestaña concreta se descarga desde su pestaña de vídeos.
fn channel_videos_url(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let tabs = ["/videos", "/shorts", "/streams", "/playlists", "/featured", "/releases", "/podcasts"];
    if tabs.iter().any(|t| url.ends_with(t)) { url.to_string() } else { format!("{url}/videos") }
}

fn load(path: &Path) -> Saved {
    let Ok(text) = std::fs::read_to_string(path) else { return Saved::default() };
    match serde_json::from_str(&text) {
        Ok(saved) => saved,
        Err(e) => {
            tracing::error!("queue.json dañado, se empieza con la cola vacía: {e}");
            let _ = std::fs::rename(path, path.with_extension("json.bak"));
            Saved::default()
        }
    }
}

fn clean_stale_temp(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE_TEMP);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_urls_get_videos_tab() {
        assert_eq!(channel_videos_url("https://www.youtube.com/@abc"), "https://www.youtube.com/@abc/videos");
        assert_eq!(channel_videos_url("https://www.youtube.com/@abc/streams"), "https://www.youtube.com/@abc/streams");
    }

    #[test]
    fn failure_prefers_error_lines() {
        let e = failure(&["This video is unavailable".into()], &["ruido".into()], None);
        assert_eq!(e.summary, "El vídeo no está disponible.");
        let e = failure(&[], &[], None);
        assert!(e.detail.contains("sin crear"));
    }
}
