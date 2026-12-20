//! Estado compartido de las herramientas y comprobación de actualizaciones en segundo plano.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Channel, Manifest, Resolved, Tool, ToolDirs, cleanup, find_update, install, is_newer, resolve_all};
use super::Origin;

#[derive(Debug, Clone, PartialEq)]
pub enum Activity {
    Checking,
    Downloading { done: u64, total: Option<u64> },
}

#[derive(Debug, Clone, Default)]
pub struct ToolsState {
    pub resolved: BTreeMap<Tool, Resolved>,
    pub activity: BTreeMap<Tool, Activity>,
    /// Último error al comprobar o instalar cada herramienta.
    pub errors: BTreeMap<Tool, String>,
    /// Resumen de la última comprobación, para mostrarlo en la interfaz.
    pub message: Option<String>,
    pub busy: bool,
}

impl ToolsState {
    pub fn missing(&self) -> Vec<Tool> {
        Tool::ALL.into_iter().filter(|t| !self.resolved.contains_key(t)).collect()
    }
}

#[derive(Clone)]
pub struct ToolManager {
    inner: Arc<Inner>,
}

struct Inner {
    dirs: ToolDirs,
    state: Mutex<ToolsState>,
    running: AtomicBool,
    on_change: Box<dyn Fn() + Send + Sync>,
}

impl ToolManager {
    /// `on_change` se llama (desde otro hilo) cada vez que cambia el estado; la interfaz lo usa
    /// para repintarse.
    pub fn new(dirs: ToolDirs, on_change: impl Fn() + Send + Sync + 'static) -> Self {
        cleanup(&dirs.updated, &Manifest::load(&dirs.updated));
        let resolved = resolve_all(&dirs);
        for (tool, r) in &resolved {
            tracing::info!(tool = tool.label(), version = ?r.version, origin = ?r.origin, exe = %r.exe.display(), "herramienta");
        }
        let state = ToolsState { resolved, ..Default::default() };
        Self {
            inner: Arc::new(Inner { dirs, state: Mutex::new(state), running: AtomicBool::new(false), on_change: Box::new(on_change) }),
        }
    }

    pub fn state(&self) -> ToolsState {
        self.lock().clone()
    }

    pub fn exe(&self, tool: Tool) -> Option<PathBuf> {
        self.lock().resolved.get(&tool).map(|r| r.exe.clone())
    }

    /// Busca e instala en segundo plano lo que falte y las versiones nuevas que toquen.
    /// Con `force` se comprueban todas aunque no haya pasado el plazo. No hace nada si ya hay una
    /// comprobación en marcha.
    pub fn check(&self, channel: Channel, force: bool) {
        if self.inner.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        std::thread::Builder::new()
            .name("tools-update".into())
            .spawn(move || {
                this.update_state(|s| {
                    s.busy = true;
                    s.message = None;
                });
                let message = this.run_check(channel, force);
                this.update_state(|s| {
                    s.busy = false;
                    s.activity.clear();
                    s.resolved = resolve_all(&this.inner.dirs);
                    s.message = message;
                });
                this.inner.running.store(false, Ordering::SeqCst);
            })
            .expect("no se pudo crear el hilo de actualización");
    }

    /// Vuelve a la versión anterior de una herramienta descargada por la app.
    pub fn rollback(&self, tool: Tool) -> anyhow::Result<String> {
        let dir = &self.inner.dirs.updated;
        let mut manifest = Manifest::load(dir);
        let current = manifest.tools.remove(&tool).ok_or_else(|| anyhow::anyhow!("no hay versión descargada de {}", tool.label()))?;
        let Some(previous) = current.previous.clone() else {
            manifest.tools.insert(tool, current);
            anyhow::bail!("no hay versión anterior de {}", tool.label());
        };
        let version = previous.version.clone();
        manifest.tools.insert(tool, *previous);
        manifest.save(dir)?;
        self.update_state(|s| s.resolved = resolve_all(&self.inner.dirs));
        tracing::info!(tool = tool.label(), %version, "vuelta a la versión anterior");
        Ok(version)
    }

    fn run_check(&self, channel: Channel, force: bool) -> Option<String> {
        let dir = self.inner.dirs.updated.clone();
        let mut manifest = Manifest::load(&dir);
        let now = unix_now();
        let mut updated = Vec::new();
        let mut failed = Vec::new();

        // yt-dlp y ffmpeg primero: con esos dos ya se puede descargar (en el primer arranque, la
        // cola empieza antes).
        for tool in [Tool::YtDlp, Tool::Ffmpeg, Tool::Deno] {
            let have = self.lock().resolved.get(&tool).cloned();
            // Las del sistema son del usuario: no se sustituyen.
            if have.as_ref().is_some_and(|r| r.origin == Origin::System) {
                continue;
            }
            let last = manifest.last_check.get(&tool).copied().unwrap_or(0);
            let due = force
                || have.is_none()
                || tool.check_every().is_some_and(|every| now.saturating_sub(last) >= every.as_secs());
            if !due {
                continue;
            }

            self.update_state(|s| {
                s.activity.insert(tool, Activity::Checking);
                s.errors.remove(&tool);
            });
            let result = (|| -> anyhow::Result<Option<String>> {
                let update = find_update(tool, channel)?;
                manifest.last_check.insert(tool, now);
                let newer = match have.as_ref().and_then(|r| r.version.as_deref()) {
                    Some(current) => is_newer(&update.version, current),
                    None => true,
                };
                if !newer {
                    return Ok(None);
                }
                tracing::info!(tool = tool.label(), version = %update.version, "instalando versión nueva");
                let entry = install(&update, &dir, |done, total| {
                    self.update_state(|s| {
                        s.activity.insert(tool, Activity::Downloading { done, total });
                    });
                    true
                })?;
                let previous = manifest.tools.remove(&tool).map(|mut old| {
                    old.previous = None;
                    Box::new(old)
                });
                manifest.tools.insert(tool, super::Entry { previous, ..entry });
                manifest.save(&dir)?;
                Ok(Some(update.version))
            })();

            match result {
                Ok(Some(version)) => updated.push(format!("{} {version}", tool.label())),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(tool = tool.label(), "no se pudo actualizar: {e:#}");
                    failed.push(tool.label());
                    self.update_state(|s| {
                        s.errors.insert(tool, format!("{e:#}"));
                    });
                }
            }
            self.update_state(|s| {
                s.activity.remove(&tool);
            });
        }
        if let Err(e) = manifest.save(&dir) {
            tracing::warn!("no se pudo guardar el manifiesto de herramientas: {e:#}");
        }

        match (updated.is_empty(), failed.is_empty()) {
            (true, true) if force => Some("Las herramientas están al día.".into()),
            (true, true) => None,
            (false, true) => Some(format!("Actualizado: {}.", updated.join(", "))),
            (true, false) => Some(format!("No se pudo actualizar: {}.", failed.join(", "))),
            (false, false) => Some(format!("Actualizado: {}. Falló: {}.", updated.join(", "), failed.join(", "))),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ToolsState> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update_state(&self, f: impl FnOnce(&mut ToolsState)) {
        f(&mut self.lock());
        (self.inner.on_change)();
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
