# YouDownload — Plan de diseño

> Revisado el 19-12-2026. **v1.0.0 lista** (para compartir con amigos): gestor de herramientas,
> motor de descarga con cola, todos los formatos, instalador Velopack y autoactualización desde
> GitHub Releases. La vista previa con miniaturas, la ventana de ajustes y los idiomas pasan a
> después de la v1.
> Fase 0, medido en release: arranque en ~0,45 s, ~60 MB de RAM, 0 % de CPU en reposo.

App de escritorio ligera en Rust, **solo para Windows**, que descarga el audio de vídeos y listas
de YouTube / YouTube Music a partir de enlaces. Tiene cola, metadatos y portada. Se instala con un
**instalador que incluye todo lo necesario** y se mantiene al día sola en dos niveles: **la propia
app** y **su motor de descarga**.

## Decisiones tomadas

| Tema | Decisión |
|---|---|
| Nombre | **YouDownload** (`YouDownload.exe`; identificador del instalador `YouDownload`) |
| Plataforma | Solo Windows 10/11 x64 |
| Motor | yt-dlp como proceso externo, con un wrapper propio |
| Runtime JS | **Deno** (el que recomienda yt-dlp) |
| Interfaz | egui / eframe 0.38 (renderer wgpu: OpenGL, con DirectX 12 de respaldo) |
| Instalador y actualizaciones | **Velopack** (ver §3.4) |
| Origen de actualizaciones | GitHub Releases de `TaobT/YouDownload` (repo público). Se puede cambiar al compilar o al ejecutar con `YOUDOWNLOAD_UPDATE_SOURCE` |
| Control de versiones | git local (rama `main`); sin remoto de momento |

---

## 1. Qué ha salido de la investigación

| Tema | Hallazgo | Consecuencia |
|---|---|---|
| Motor de descarga | YouTube cambia su web a menudo. Las librerías Rust puras (`rusty_ytdl` 0.7.4, `rustypipe`) van por detrás y se rompen. **yt-dlp** (2026.12.12) es el estándar y se corrige en horas o días. | Usar yt-dlp como proceso externo, actualizable por separado de la app. |
| Runtime JS | Desde yt-dlp 2025.11.12, YouTube necesita un **runtime JavaScript externo** (sistema EJS). Soportados: **Deno ≥ 2.3** (activado por defecto, recomendado, con sandbox), Node ≥ 22, QuickJS-NG ≥ 0.12, Bun (obsoleto). El `yt-dlp.exe` oficial ya trae EJS, pero no el runtime. | La app incluye y gestiona su propio Deno. |
| PO tokens | YouTube está extendiendo los "PO tokens". yt-dlp elige clientes que no los piden; hay plugins opcionales (bgutil, getpot-wpc). | Fase avanzada: soporte opcional de plugin y cookies. |
| Tu equipo hoy | yt-dlp 2026.10.26 instalado con pip **sin** `yt-dlp-ejs`, Node 20 (menor que 22), sin Deno. ffmpeg en `D:\Apps\ffmpeg`. .NET SDK 9. | Tu yt-dlp actual solo funciona a medias con YouTube. La app usará sus propias copias. |
| Crate `yt-dlp` (2.11.1) | Activo, pero GPL-3.0, arrastra muchas dependencias (reqwest, lofty, moka, zip, tar, xz2…) y no gestiona el runtime JS. | Mejor un wrapper propio pequeño (~500 líneas) con control total. |
| GUI | **egui/eframe 0.38.1** (dic-2026, muy activo, MIT/Apache, accesibilidad con AccessKit). iced 0.14.0 (dic-2025). Slint 1.19.1 (licencia GPL / royalty-free / comercial). | **egui/eframe** (ver §3.3). |
| Instalador | **Velopack** 1.2.161: instalador y actualizaciones en uno, instalación por usuario sin administrador, actualizaciones delta, origen local o GitHub. **Inno Setup** 7.1.1: asistente clásico, en español, modo oscuro, pero sin actualizador propio. | **Velopack** (ver §3.4). |

Descargas de las herramientas (Windows x64, hoy):

| Herramienta | Origen | Tamaño de la descarga |
|---|---|---|
| yt-dlp.exe 2026.12.12 | github.com/yt-dlp/yt-dlp | 23,7 MB |
| Deno 2.9.9 | github.com/denoland/deno | 44,4 MB (zip) |
| ffmpeg (shared) | github.com/yt-dlp/FFmpeg-Builds | 92,6 MB (zip) |

---

## 2. Arquitectura general

```
┌──────────────────────────── YouDownload.exe ────────────────────────────────┐
│                                                                             │
│  Hilo UI (eframe/egui)                 Runtime tokio (hilo aparte)          │
│  ┌──────────────────┐   Command (mpsc) ┌─────────────────────────────────┐  │
│  │ Vistas: cola,    │ ───────────────▶ │ Core                             │  │
│  │ añadir, ajustes, │                  │  ├─ Scheduler de la cola         │  │
│  │ historial,       │ ◀─────────────── │  ├─ Probe (metadatos, playlists) │  │
│  │ herramientas     │   Event + repaint│  ├─ Jobs (procesos yt-dlp)       │  │
│  └──────────────────┘                  │  ├─ ToolManager (yt-dlp/ffmpeg/Deno)│
│                                        │  ├─ AppUpdater (Velopack)        │  │
│                                        │  └─ Config / Historial / Logs    │  │
│                                        └───────────────┬─────────────────┘  │
└────────────────────────────────────────────────────────┼────────────────────┘
                                                         │ spawn (sin ventana)
                                           yt-dlp.exe ──▶ deno.exe
                                                      └─▶ ffmpeg.exe
```

- **La UI nunca bloquea.** Envía `Command` al core y recibe `Event` (progreso, estado, errores).
  Cada evento llama a `ctx.request_repaint()`, así que en reposo la app no consume CPU.
- **El estado de la cola vive en el core** y se guarda en disco: los trabajos sin terminar
  sobreviven a un cierre o reinicio.

---

## 3. Decisiones técnicas

### 3.1 Motor: yt-dlp como proceso externo, con wrapper propio

Comando base de una descarga (simplificado):

```
yt-dlp --ignore-config --no-playlist
  -f "bestaudio/best" -x --audio-format mp3 --audio-quality 0
  --embed-metadata --embed-thumbnail --convert-thumbnails jpg
  --ffmpeg-location "<tools>\ffmpeg"
  --js-runtimes "deno:<tools>\deno.exe"
  -o "<carpeta>\%(artist,uploader)s - %(title)s.%(ext)s"
  --quiet --progress --newline
  --progress-template "download:@@P %(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s"
  --progress-template "postprocess:@@PP %(progress.postprocessor)s|%(progress.status)s"
  --print "after_move:@@DONE %(filepath)s"
  <URL>
```

- `--ignore-config`: la configuración global del usuario no interfiere.
- Las líneas con prefijo `@@` se parsean de forma fiable. El resto de stdout/stderr va al log y
  se usa para dar mensajes de error claros (vídeo privado, restricción de edad, 403…).
- Metadatos y listas: `yt-dlp -J --flat-playlist <URL>` devuelve JSON (título, canal, duración,
  miniatura, entradas de la lista).
- **Windows:** los procesos se lanzan con `CREATE_NO_WINDOW`, sin parpadeo de consola. Cancelar
  mata el árbol completo con un *Job Object*, porque yt-dlp lanza ffmpeg como hijo.
- **Pausa/reanudar:** se detiene el proceso y se conserva el `.part`. Al reanudar, yt-dlp
  continúa donde se quedó (`--continue`).

### 3.2 Gestor de herramientas (ToolManager)

- **El instalador ya trae** yt-dlp, Deno y ffmpeg (`current\tools\`): la app funciona sin
  internet desde el primer minuto, salvo para descargar, claro.
- Las **versiones nuevas** que baja la app van a `%LocalAppData%\YouDownload\tools\`, fuera de la carpeta
  que Velopack reemplaza en cada actualización. El ToolManager usa siempre la versión más nueva de
  las dos ubicaciones.
- **Actualización de yt-dlp:** comprueba la última versión al arrancar (como mucho una vez al día,
  para no chocar con el límite de 60 peticiones/hora de la API de GitHub). Canal `stable` o
  `nightly`. Verifica el SHA-256 con `SHA2-256SUMS`. Guarda la versión anterior para volver atrás
  con un clic si la nueva falla. Botón "Actualizar motor ahora".
- **Deno y ffmpeg:** comprobación semanal o manual, con verificación SHA-256.
- **Modo portable** (`Portable.zip` de Velopack): todo se guarda junto al `.exe`.

### 3.3 GUI: egui / eframe

Por qué egui frente a iced o Slint:

- Modo inmediato: ideal para barras de progreso que cambian continuamente, con poco código.
- Proyecto muy vivo (0.38.1 salió el 15-12-2026), licencia permisiva y accesibilidad incluida.
- Temas claro/oscuro fáciles de personalizar; carga de imágenes (miniaturas) con `egui_extras`.
- **Renderer wgpu** (el de serie en eframe 0.38) con **OpenGL preferido y DirectX 12 de respaldo**
  (`src/gpu.rs`). Medido en tu equipo (RTX 3060), en el Administrador de tareas: OpenGL ≈ 44 MB,
  DirectX 12 ≈ 118 MB; la diferencia es memoria del driver. DirectX 12 cubre los equipos sin
  OpenGL útil (VMs, Windows sin drivers) gracias a WARP, el render por software de Windows.
  Vulkan no se abre: carga capas de terceros (overlays de juegos) y llena el log de errores.
- iced sería la alternativa (arquitectura Elm, más estructura), pero su última versión es de hace
  un año. Slint tiene una licencia más restrictiva.

### 3.4 Instalador y actualizaciones: Velopack

**Por qué Velopack.** Con una sola herramienta se resuelven el instalador y las actualizaciones:

- **Instala por usuario, sin pedir administrador.** Así la app puede actualizarse a sí misma y
  actualizar sus herramientas sin avisos de UAC.
- **Actualizaciones delta.** El instalador lleva ~150 MB de herramientas, pero una actualización
  de la app solo descarga lo que ha cambiado (unos pocos MB).
- **El origen se cambia sin tocar código.** `AutoSource` acepta una carpeta local hoy y la URL del
  repositorio de GitHub mañana.
- El crate de Rust está mantenido (1.2.161, oct-2026).

**Experiencia de instalación.** `Setup.exe` es de un clic: muestra una imagen de bienvenida
(splash) con el logo mientras instala, crea accesos directos en el menú Inicio y el escritorio,
añade la entrada en "Aplicaciones instaladas" para desinstalar y abre la app al terminar. No tiene
asistente ni permite elegir carpeta (salvo con `Setup.exe --installto <carpeta>`).

**Estructura tras instalar:**

```
%LocalAppData%\YouDownload\
├─ YouDownload.exe            # lanzador
├─ Update.exe           # actualizador de Velopack
├─ current\             # se reemplaza entero en cada actualización
│  ├─ YouDownload.exe
│  └─ tools\            # versiones incluidas en el instalador
│     ├─ yt-dlp.exe
│     ├─ deno.exe
│     └─ ffmpeg\        # ffmpeg.exe, ffprobe.exe y sus DLL
├─ tools\               # versiones más nuevas que descarga la app
├─ logs\
└─ cache\               # miniaturas

%AppData%\YouDownload\         # se conserva al desinstalar
├─ config.toml
├─ history.jsonl
└─ queue.json
```

**Flujo de actualización de la app:**
1. Al arrancar, y cada pocas horas, comprueba si hay versión nueva.
2. La descarga en segundo plano, con progreso.
3. Muestra un aviso: "Versión 0.3.0 lista · Ver cambios · Reiniciar ahora".
4. Se aplica al reiniciar, o sola en el siguiente arranque. Nunca reinicia con descargas activas.

Canales: `estable` y `beta`.

**Publicar una versión (en local), con `scripts\release.ps1`:**
1. `cargo build --release`.
2. `scripts\fetch-tools.ps1` descarga yt-dlp, Deno y ffmpeg a `vendor\tools\`, verifica su SHA-256
   y los deja en caché.
3. Prepara `dist\` con el `.exe` y `tools\`.
4. Ejecuta `vpk pack` con la versión de `Cargo.toml`, el icono y el splash.
5. El resultado queda en `Releases\`: `Setup.exe`, `Portable.zip`, paquetes `full`/`delta` y
   `releases.win.json`. Las apps instaladas que apunten a esa carpeta ven la nueva versión.

Requisito en tu equipo: `vpk`, que se instala con `dotnet tool install -g vpk`. Necesita el SDK
de .NET 8. Tienes el 9: hay que comprobar si basta o instalar el 8. Solo hace falta para empaquetar;
los usuarios no necesitan .NET.

**Alternativa descartada: Inno Setup 7.1.1.** Ofrece asistente clásico en español con modo oscuro
y puede descargar y extraer archivos durante la instalación. Pero no actualiza la app: habría que
montar otro sistema aparte, y cada actualización bajaría el instalador completo.

### 3.5 Qué necesita un Windows recién instalado

| Requisito | Cómo se cubre |
|---|---|
| Runtime de Visual C++ (`vcruntime140.dll`): los `.exe` de Rust lo usan por defecto y un Windows nuevo puede no tenerlo | Compilar con CRT estático (`+crt-static` en `.cargo/config.toml`). El `.exe` no depende de nada externo. |
| Gráficos | wgpu con OpenGL; si no hay OpenGL de hardware, DirectX 12 o WARP (ver §3.3). |
| yt-dlp | `yt-dlp.exe` oficial: autocontenido, Windows 10+. Incluido en el instalador. |
| Runtime JS | `deno.exe`: autocontenido. Incluido en el instalador. |
| ffmpeg | Build *shared* con sus DLL en la misma carpeta. Incluida en el instalador. |
| Permisos | Instalación por usuario, sin administrador. |
| SmartScreen | Un `Setup.exe` sin firmar muestra "Windows protegió su PC" → "Más información" → "Ejecutar de todas formas". Desaparece firmando el código (fase 4). |

**Prueba en limpio:** cada versión se prueba en **Windows Sandbox** (incluido en Windows 11 Pro),
que es un Windows nuevo y desechable.

### 3.6 Configuración, datos y logs

- `config.toml`, historial y cola en `%AppData%\YouDownload\` (serde + toml). Sobreviven a
  actualizaciones y desinstalaciones.
- Historial en `history.jsonl` (búsqueda en memoria; bastan miles de entradas). Además se usa el
  archivo `--download-archive` de yt-dlp para saltar duplicados.
- Logs con `tracing` y rotación diaria en `%LocalAppData%\YouDownload\logs\`. Visor dentro de la app con
  botón "Copiar diagnóstico".
- Idiomas: español e inglés (`rust-i18n`).

---

## 4. Funciones

### Fase 1 — MVP (v1.0.0)
- [x] Pegar uno o varios enlaces (Ctrl+V en cualquier parte). Detecta vídeo, lista, canal o
      YouTube Music. *(Arrastrar y soltar: pendiente.)*
- [ ] Vista previa: miniatura, título, canal, duración. *(Después de la v1; título, canal y
      duración ya salen en la cola en cuanto yt-dlp los da.)*
- [x] Formatos: **MP3, M4A (AAC), Opus, FLAC, WAV, OGG** y **"Original sin recodificar"**.
- [x] Calidad: máxima (VBR) o 128/192/256/320 kbps. Opus, FLAC, WAV y Original no se recodifican.
- [x] Cola con descargas simultáneas (1–5). Muestra progreso, velocidad, tiempo restante y
      tamaño. Acciones: cancelar, reintentar, quitar, abrir archivo, abrir carpeta.
- [x] Carpeta de destino y plantilla de nombre (`%(artist,uploader)s - %(title)s`). *(Editarla
      desde la interfaz llega con la ventana de ajustes.)*
- [x] Metadatos y portada cuadrada incrustados.
- [x] ToolManager: herramientas incluidas y actualización automática de yt-dlp.
- [~] Ajustes persistentes y tema claro, oscuro o del sistema. *(Ventana de ajustes e idiomas:
      después de la v1.)*
- [x] **Instalador Velopack** y **autoactualización** desde GitHub Releases
      (`scripts\release.ps1`). Desde la 1.0.1 el Setup (18 MB) no lleva las herramientas: con
      ellas dentro (160 MB) Defender lo marcaba como `Trojan:Win32/Wacatac.B!ml` (falso positivo
      heurístico). La app las descarga y verifica en el primer arranque.

### Fase 2 — Comodidad (v0.2)
- [ ] Listas: elegir pistas con casillas, rangos, orden inverso, número de pista en el nombre,
      subcarpeta por lista y archivo **.m3u**.
- [ ] **Vigilar el portapapeles:** al copiar un enlace de YouTube se ofrece añadirlo (se puede
      desactivar).
- [ ] Historial con búsqueda, volver a descargar y aviso de "ya descargado".
- [ ] Notificaciones de Windows al terminar y **progreso en la barra de tareas**.
- [ ] Icono en la bandeja: minimizar y seguir descargando.
- [ ] Pausa y reanudar, reintentos automáticos con espera creciente, límite de velocidad, proxy.
- [ ] **Presets** ("Música: MP3 320 + portada", "Podcast: Opus 64k mono"…).
- [ ] Acciones al terminar la cola: abrir carpeta, reproducir o apagar el equipo.
- [ ] Atajos de teclado y una sola instancia: abrir un enlace con la app lo añade a la ventana
      que ya está abierta.

### Fase 3 — Avanzado (v0.3+)
- [ ] **Recortar** inicio y fin (`--download-sections`).
- [ ] **Dividir por capítulos** (`--split-chapters`), útil para álbumes completos.
- [ ] **SponsorBlock:** quitar partes que no son música, intros y patrocinios.
- [ ] **Normalizar volumen** (EBU R128 / loudnorm).
- [ ] **Buscar en YouTube** desde la app (`ytsearch`) con resultados y miniaturas.
- [ ] Editor de metadatos antes de descargar. Separa "Artista - Título" automáticamente.
- [ ] **Sincronizar listas:** una lista se vincula a una carpeta y la app baja solo lo nuevo.
- [ ] Letras sincronizadas `.lrc` (API pública de LRCLIB).
- [ ] Cookies (archivo `cookies.txt` o navegador) para vídeos con restricción de edad o de
      miembros. Plugin opcional de PO tokens.

### Fase 4 — Pulido y distribución
- [x] Repositorio público en GitHub con releases (`scripts\release.ps1` + `gh release create`).
- [ ] Publicar desde GitHub Actions.
- [ ] Firma de código (`Setup.exe` y `.exe`) para quitar el aviso de SmartScreen.
- [ ] ffmpeg reducido solo con lo necesario para audio, para adelgazar el instalador.
- [ ] Adelgazar el `.exe` (15,7 MB): compilar wgpu solo con OpenGL y DirectX 12, sin Vulkan.

---

## 5. Boceto de la interfaz

```
┌──────────────────────────────────────────────────────────────────┐
│ YouDownload                              [Buscar] [Ajustes] [◐]  │
├──────────────────────────────────────────────────────────────────┤
│ [ Pega enlaces aquí (Ctrl+V)…                        ] [Añadir]  │
│ Formato [MP3 ▾]  Calidad [320 kbps ▾]  Preset [Música ▾]         │
│ Carpeta  D:\Música\YouTube                             [Cambiar] │
├──────────────────────────────────────────────────────────────────┤
│  Cola (3)   Completados (12)   Historial                         │
│ ┌──────┐ Artista – Canción                 03:45  ▓▓▓▓▓▓░░░ 64%  │
│ │ mini │ 2,1 MB/s · quedan 4 s · 5,8 MB                 [⏸] [✕]  │
│ └──────┘                                                         │
│ ┌──────┐ Otra canción                      04:12  En espera      │
│ │ mini │                                                [✕]      │
│ └──────┘                                                         │
├──────────────────────────────────────────────────────────────────┤
│ yt-dlp 2026.12.12 ✓  Deno ✓  ffmpeg ✓   2 activas · 1 en espera  │
└──────────────────────────────────────────────────────────────────┘
```

---

## 6. Estructura del proyecto

```
AudioDownloader/
├─ Cargo.toml
├─ build.rs                 # icono y manifiesto de Windows (winresource)
├─ .cargo/config.toml       # CRT estático
├─ assets/                  # icono, splash del instalador, fuentes
├─ locales/                 # es.yml, en.yml
├─ scripts/
│  ├─ make-icon.py          # genera icon.ico, icon.png y splash.png        (hecho)
│  ├─ fetch-tools.ps1       # descarga y verifica yt-dlp, Deno, ffmpeg → vendor\tools
│  └─ release.ps1           # compila, prepara dist\ y ejecuta vpk pack → Releases\
└─ src/
   ├─ main.rs               # VelopackApp, rutas, logs, ventana, renderer DX12   (hecho)
   ├─ app.rs                # ventana principal (eframe::App)                    (hecho)
   ├─ theme.rs              # acento, tipografía, claro/oscuro/sistema           (hecho)
   ├─ paths.rs              # carpetas de datos; instalada / portable / dev      (hecho)
   ├─ config.rs             # ajustes en config.toml, a prueba de archivos rotos (hecho)
   ├─ logging.rs            # logs con rotación diaria y pánicos al log          (hecho)
   ├─ links.rs              # detectar y normalizar enlaces de YouTube           (hecho)
   ├─ ui/                   # cuando app.rs crezca: queue, settings, history, tools…
   ├─ engine/               # (no `core`: choca con el crate `core` de Rust)
   │  ├─ mod.rs             # Command / Event, arranque del runtime tokio
   │  ├─ queue.rs           # scheduler, concurrencia, reintentos, persistencia
   │  ├─ job.rs             # modelo de trabajo y estados
   │  └─ ytdlp.rs           # constructor de comandos, probe (-J), parser de progreso
   ├─ tools/                # localizar, verificar y actualizar herramientas
   ├─ updater.rs            # actualizaciones de la app (Velopack)
   ├─ history.rs
   └─ platform.rs           # Job Objects, barra de tareas, sin ventana de consola
```

## 7. Crates principales

| Crate | Uso |
|---|---|
| `eframe` / `egui` / `egui_extras` 0.38 | Interfaz e imágenes |
| `tokio` 1.54 | Procesos, tareas y canales |
| `velopack` 1.2 | Instalación, hooks y actualizaciones de la app |
| `reqwest` 0.13 (rustls) | Descargar herramientas y consultar la API de GitHub |
| `zip`, `sha2` | Extraer y verificar herramientas |
| `serde`, `serde_json`, `toml`, `directories` 6 | Configuración y rutas |
| `rfd` 0.18 | Diálogo para elegir carpeta |
| `arboard` 3.7 | Portapapeles |
| `notify-rust` 4.19, `tray-icon` 0.28 | Notificaciones y bandeja |
| `rust-i18n` 4 | Idiomas |
| `tracing` (+ subscriber, appender) | Logs |
| `windows` | Job Objects y progreso en la barra de tareas |
| `winresource` (build) | Icono y metadatos del `.exe` |

Perfil de release: `lto = "fat"`, `codegen-units = 1`, `strip = true`, `opt-level = 3`.

---

## 8. Riesgos y cómo se mitigan

| Riesgo | Mitigación |
|---|---|
| YouTube rompe yt-dlp | Actualización diaria, canal nightly, botón "Actualizar motor" y volver a la versión anterior. |
| Se exigen PO tokens en más clientes | Plugin opcional y cookies (fase 3). Mensajes de error que explican qué hacer. |
| En Windows fallan las cookies de Chrome/Edge (cifrado ligado a la app) | Recomendar Firefox o un archivo `cookies.txt`. |
| SmartScreen o el antivirus desconfían de un `.exe` sin firmar | Firma de código (fase 4). Mientras tanto, explicar el aviso. |
| Límite de la API de GitHub (60 peticiones/hora sin token) | Comprobar como mucho una vez al día y guardar el resultado. |
| `vpk` pide .NET 8 y tienes el 9 | Comprobarlo al montar el script; si no basta, instalar el SDK 8 (solo en tu equipo). |
| Instalador grande (~150 MB, sobre todo ffmpeg y Deno) | Aceptable para "todo incluido"; las actualizaciones son delta. ffmpeg reducido en la fase 4. |
| Aspecto legal | Uso personal o contenido con permiso. Aviso en "Acerca de". |

---

## 9. Hoja de ruta

1. **Fase 0 — Esqueleto:** proyecto `cargo` con ventana eframe, CRT estático, configuración, logs,
   icono, y `VelopackApp` desde el primer día.
2. **Fase 1 — MVP:** ToolManager → descarga → cola → formatos y metadatos → empaquetado →
   autoactualización → **v1.0.0**. Pendiente: vista previa con miniaturas, ventana de ajustes,
   idiomas.
3. **Fase 2:** listas, historial, portapapeles, notificaciones, bandeja, presets.
4. **Fase 3:** recortes, capítulos, SponsorBlock, normalización, búsqueda, sincronizar listas.
5. **Fase 4:** GitHub Actions, firma de código, ffmpeg reducido.

## 10. Decisiones pendientes

Ninguna por ahora.
