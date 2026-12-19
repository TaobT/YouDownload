//! Detalles de Windows: procesos sin ventana de consola, agrupados en un Job Object para poder
//! terminar el árbol entero (yt-dlp lanza ffmpeg y Deno), y abrir archivos en el Explorador.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows::core::PCWSTR;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Un Job Object de Windows. Al soltarlo (o si la app se cierra de golpe) Windows termina todos
/// los procesos que contiene, así nunca quedan yt-dlp o ffmpeg huérfanos.
pub struct ProcessGroup(HANDLE);

// El handle es un identificador del kernel; se puede usar desde cualquier hilo.
unsafe impl Send for ProcessGroup {}
unsafe impl Sync for ProcessGroup {}

impl ProcessGroup {
    fn new() -> Result<Self> {
        unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null()).context("CreateJobObjectW")?;
            let group = Self(job);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .context("SetInformationJobObject")?;
            Ok(group)
        }
    }

    fn assign(&self, child: &Child) -> Result<()> {
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }.context("AssignProcessToJobObject")
    }

    /// Termina el proceso y todos sus hijos.
    pub fn kill(&self) {
        if let Err(e) = unsafe { TerminateJobObject(self.0, 1) } {
            tracing::warn!("no se pudo terminar el grupo de procesos: {e}");
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Lanza `cmd` sin ventana de consola, con stdout y stderr capturados en UTF-8, dentro de su
/// propio grupo de procesos.
pub fn spawn_hidden(cmd: &mut Command) -> Result<(Child, ProcessGroup)> {
    let group = ProcessGroup::new()?;
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // yt-dlp es Python: así escribe títulos con tildes, emojis, etc. en UTF-8.
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8");
    let child = cmd.spawn().with_context(|| format!("no se pudo ejecutar {}", cmd.get_program().to_string_lossy()))?;
    if let Err(e) = group.assign(&child) {
        // Sin grupo seguiría funcionando, pero cancelar no cerraría ffmpeg: mejor saberlo.
        tracing::warn!("no se pudo meter el proceso en su grupo: {e:#}");
    }
    Ok((child, group))
}

/// Abre un archivo o carpeta con la aplicación predeterminada.
pub fn open(path: &Path) {
    if let Err(e) = Command::new("explorer").arg(path).spawn() {
        tracing::warn!("no se pudo abrir {}: {e}", path.display());
    }
}

/// Abre el Explorador con el archivo seleccionado.
pub fn reveal(path: &Path) {
    // `/select,` y la ruta van juntos y la ruta entre comillas: hay que pasarlo sin reescapar.
    let arg = format!("/select,\"{}\"", path.display());
    if let Err(e) = Command::new("explorer").raw_arg(arg).spawn() {
        tracing::warn!("no se pudo mostrar {}: {e}", path.display());
    }
}
