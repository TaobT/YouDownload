# YouDownload

Descarga el audio de vídeos, listas y canales de YouTube. Es una app ligera para Windows escrita
en Rust y se encarga de todo: no hay que instalar nada más.

## Instalar

1. Descarga **`YouDownload-win-Setup.exe`** de la
   [última versión](https://github.com/TaobT/YouDownload/releases/latest).
2. Ábrelo. Como la app no está firmada, Windows avisará con «Windows protegió su PC»: pulsa
   **Más información** y luego **Ejecutar de todas formas**.
3. Se instala solo para tu usuario, sin pedir permisos de administrador, y crea accesos directos
   en el escritorio y en el menú Inicio.
4. La primera vez que la abras descargará lo que necesita (yt-dlp, ffmpeg y Deno, unos 140 MB)
   desde sus páginas oficiales, comprobando cada archivo. Mientras tanto ya puedes ir pegando
   enlaces: empezarán solos.

¿Prefieres no instalar nada? Descarga `YouDownload-win-Portable.zip`, descomprímelo donde quieras
y abre `YouDownload.exe`.

**Se actualiza sola.** Cuando sale una versión nueva, la app la descarga y ofrece reiniciar; si no
reinicias, se instala al cerrarla. yt-dlp, que es lo que suele romperse cuando YouTube cambia algo,
se revisa cada día y Deno cada semana; el botón «Comprobar» de la barra de abajo lo fuerza.

## Qué hace

- Pega uno o varios enlaces con Ctrl+V en cualquier parte de la ventana: vídeos, Shorts,
  YouTube Music, listas y canales.
- Formatos: MP3, M4A (AAC), Opus, FLAC, WAV, OGG y el original sin recodificar. Calidad de
  128 kbps a máxima (VBR).
- Guarda título, artista y portada (recortada a cuadrado) dentro del archivo.
- Varias descargas a la vez, con progreso, cancelar y reintentar. Si cierras la app, la cola sigue
  donde estaba al volver a abrirla.
- Usa [yt-dlp](https://github.com/yt-dlp/yt-dlp), [ffmpeg](https://ffmpeg.org) y
  [Deno](https://deno.com), que descarga y mantiene al día ella sola. Si ya tienes ffmpeg
  instalado, usa el tuyo.

Úsala solo con contenido que tengas derecho a descargar.

## Desinstalar

Configuración → Aplicaciones → YouDownload → Desinstalar. Las canciones descargadas no se borran.

## Compilar

Hace falta Rust (toolchain MSVC). Para el instalador, además, el SDK de .NET 8 o posterior y
`vpk` (`dotnet tool install -g vpk`).

```powershell
cargo run --bin fetch-tools   # descarga yt-dlp, Deno y ffmpeg verificados en vendor\tools
cargo run                     # abre la app en modo desarrollo
.\scripts\release.ps1         # genera Setup.exe, el portable y los paquetes en Releases\
```

Para sacar una versión nueva: sube `version` en `Cargo.toml`, ejecuta `.\scripts\release.ps1` y
sube el contenido de `Releases\` a una release de GitHub con la etiqueta `vX.Y.Z`. Las versiones
instaladas la encontrarán solas.
