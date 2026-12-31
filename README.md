<img src="assets/icon.svg" width="64" height="64" alt="muxdesk">

# muxdesk

**ES:** Taller nativo en Rust (MIT), ultrarrápido y GPU-acelerado (sin Electron ni webviews) para inspeccionar carpetas de vídeos en milisegundos, diagnosticar reproducción directa (**DirectPlay X-Ray**), editar/limpiar pistas, idiomas y subtítulos por lote **sin recodificar**, sincronizar subtítulos con waveform y exportar clips con vista previa.

**EN:** Fast, native, GPU-accelerated Rust desktop workshop (MIT, no Electron/webviews) to inspect video folders in milliseconds, diagnose **DirectPlay X-Ray** compatibility, batch-edit tracks, languages, and external subtitles **losslessly (stream-copy)**, sync subtitles with a waveform, and export clips from a quick preview.

> **Qué NO es / What it is NOT:** `muxdesk` no es un reproductor tipo VLC/IINA. Es un taller *file-first* diseñado para ir fluido incluso en discos HDD de 5400 RPM y equipos con 8 GB de RAM.

---

## Capturas / Screenshots

| Explorador + DirectPlay X-Ray | Waveform GPU & Sincronización (`Ctrl+Shift+S`) |
|---|---|
| ![DirectPlay X-Ray](assets/screenshots/01-inspector-xray.png) | ![Waveform Sync](assets/screenshots/02-waveform-sync.png) |

| Editor por lote + DRY-RUN | Vista previa (`Space`) + Clips & Jellyfin |
|---|---|
| ![Batch Dry-Run](assets/screenshots/03-batch-dryrun.png) | ![Quick Preview & Clips](assets/screenshots/04-preview-clips.png) |

---

## Características / Features

### Fase 1 / Phase 1

- **Escaneo instantáneo sin tormenta de `ffprobe` / Zero `ffprobe` storm:**
  Parsers nativos en Rust para cabeceras **Matroska/WebM (EBML)** e **ISO BMFF (MP4/M4V/MOV)** que saltan los *clusters* y `mdat` vía `seek`, caché **SQLite** por `(path, size, mtime)` con escritura por lotes, y escaneo paralelo con `rayon` en un pool acotado y amigable con HDD (`--threads` en CLI; cancelación limpia).
- **UI siempre fluida / Never blocks the UI:**
  Construida con `eframe`/`egui` (`glow` GPU). Escaneo, detección de herramientas, diálogos de carpeta, waveform, vista previa y remuxado corren en hilos en segundo plano.
- **DirectPlay X-Ray:**
  4 perfiles integrados (`chrome_web`, `iphone_safari`, `generic_tv`, `vaapi_modest`) + perfiles personalizados en **TOML/JSON**. Detecta y explica exactamente por qué un archivo forzaría transcodificación (p. ej. HEVC 10-bit sin decodificación HW, audio TrueHD 7.1 → downmix, subtítulos bitmap PGS/VobSub → burn-in por CPU).
- **Editor de reglas por lote + DRY-RUN obligatorio / Batch Rules & Mandatory Dry-Run:**
  Interfaz para editar la regla y filtrar pistas por idioma ISO 639-2, remapear etiquetas (p. ej. `und → glg`), reordenar pistas, actualizar títulos y flags `default`/`forced`, eliminar subtítulos bitmap y emparejar automáticamente `.srt`/`.ass`/`.vtt` externos por nombre o episodio (`S01E03`, `1x03`, subcarpeta `Subs/`). El diff DRY-RUN (`+ - ~ ⇄ ! =`) es obligatorio antes de aplicar.
- **Lossless y seguro por defecto / Lossless & Safe by Default:**
  Usa `mkvmerge` (si está instalado, preferido para MKV) o `ffmpeg -c copy` sin recodificar vídeo ni audio. Remux paralelo acotado (`1..=4` jobs, por defecto 2), escritura a un archivo temporal en el mismo filesystem, validación de cabeceras y número de pistas antes de sustituir el original, copia `.bak` con **Rollback** en 1 clic.
- **CLI compañero (`muxdesk`):** Comparte el 100 % del motor `crates/core`.

### Fase 2 / Phase 2

- **Sincronización visual de subtítulos con waveform en GPU / GPU waveform subtitle sync:**
  Panel inferior (`Ctrl+Shift+S`) con forma de onda de audio renderizada en GPU, pistas de subtítulos y afinado por:
  - **Arrastre directo** de la pista de subtítulos para ajustar el offset (*drag-to-offset*).
  - **Nudges** `±50 ms` y `±500 ms` más offset numérico exacto.
  - **Vista previa de líneas cercanas** al cursor tras aplicar el desplazamiento.
  - **Auto-alinear**: usa `alass` si está disponible o el correlacionador integrado de energía de voz del audio (extracción de waveform con caché SQLite), mostrando offset, confianza y método antes de aplicar.
  - Soporta **subtítulos externos** (`.srt`, `.ass`, `.ssa`/`.vtt`) y **subtítulos internos** con desplazamiento **lossless** dentro del vídeo (`--internal-sub`).
  - Aplicación segura con copia `.bak` y rollback.

### Fase 3 / Phase 3

- **Vista previa rápida / Quick Preview (`Space`):**
  Ventana flotante con *scrubber* de fotogramas GPU, overlay de subtítulo en vivo, salto de `±1s`/`±5s`, selección de pista de audio/subtítulo y previsualización de audio.
- **Marcadores de recorte `I`/`O`:** fija inicio/fin del clip directamente en la vista previa.
- **Presets rápidos de exportación / Fast clip presets:**
  `Lossless (-c copy)`, `Discord <10 MB`, `Shorts 9:16`, `H.264 VAAPI safe` (VAAPI si hay GPU, si no `libx264`; desactivable con `--no-hw`).
- **Hook de refresco de librería Jellyfin / Optional Jellyfin library refresh hook:**
  Configuración guardada en `jellyfin.toml` (directorio de configuración del usuario), test de conexión y refresh automático tras aplicar un lote.

---

## Arquitectura del Workspace / Workspace Layout

```text
muxdesk/
├── crates/
│   ├── core/                  # muxdesk-core
│   │   └── src/
│   │       ├── model.rs       # MediaFile, pistas, formato de tiempo/tamaño
│   │       ├── parser/
│   │       │   ├── mod.rs     # Detección de contenedor y fallback
│   │       │   ├── ebml.rs    # Parser nativo Matroska/WebM (EBML)
│   │       │   └── mp4.rs     # Parser nativo ISO BMFF (MP4/M4V/MOV)
│   │       ├── cache.rs       # Caché SQLite por (path, size, mtime)
│   │       ├── scanner.rs     # Escaneo rayon acotado, caché y progreso
│   │       ├── directplay.rs  # DirectPlay X-Ray + perfiles integrados
│   │       ├── rules.rs       # BatchRule, plan_file y diff DRY-RUN
│   │       ├── matcher.rs     # Emparejado de episodios y subtítulos externos
│   │       ├── remux.rs       # Remux lossless mkvmerge/ffmpeg, validación y .bak
│   │       ├── sync.rs        # Offset de subtítulos, alass y correlación de audio
│   │       ├── waveform.rs    # Extracción y caché de waveform
│   │       ├── preview.rs     # Extracción de fotogramas y vista previa
│   │       ├── clip.rs        # Exportación de clips y presets
│   │       ├── tools.rs       # Detección ffmpeg/ffprobe/mkvmerge/alass
│   │       └── jellyfin.rs    # Configuración, test y refresh de Jellyfin
│   ├── cli/                   # muxdesk: binario CLI compañero
│   └── app/                   # muxdesk-gui: interfaz de escritorio nativa GPU
│       └── src/
│           ├── main.rs        # App, atajos de teclado y drag & drop
│           ├── state.rs       # Estado, hilos, planner y acciones
│           └── ui/            # topbar, table, detail, batch, waveform_sync,
│                              # preview_modal, clips
├── profiles/                  # Perfil DirectPlay X-Ray de ejemplo (TOML)
└── rules/                     # Regla por lote de ejemplo (TOML)
```

---

## Dependencias opcionales / Optional External Tools

`muxdesk` arranca y funciona para inspección, DirectPlay X-Ray y DRY-RUN **sin ninguna dependencia externa**. Al abrirse detecta automáticamente qué herramientas están disponibles y muestra su estado en un banner:

| Herramienta / Tool | Uso / Purpose |
|---|---|
| `ffmpeg` | Remux lossless (`-c copy`), vista previa de fotogramas, waveform, exportación de clips y respaldo de inspección |
| `ffprobe` | Respaldo opcional de inspección para formatos heredados |
| `mkvmerge` (`mkvtoolnix`) | Motor preferido para remux nativo de contenedores Matroska (`.mkv`/`.webm`) |
| `alass` (`alass-cli`) | Auto-alineación automática de subtítulos (`muxdesk sync --auto` y botón Auto-alinear) |

### Instalación de herramientas opcionales / Installing optional tools

**Debian / Ubuntu:**
```bash
sudo apt install ffmpeg mkvtoolnix
# Opcional / Optional (auto-align):
cargo install alass-cli
```

**Arch Linux:**
```bash
sudo pacman -S ffmpeg mkvtoolnix-cli
# Opcional / Optional (auto-align):
cargo install alass-cli
```

**macOS (Homebrew):**
```bash
brew install ffmpeg mkvtoolnix
# Opcional / Optional (auto-align):
cargo install alass-cli
```

**Windows (winget):**
```powershell
winget install Gyan.FFmpeg MoritzBunkus.MKVToolNix
# Opcional / Optional (auto-align):
cargo install alass-cli
```

---

## Compilación y ejecución / Build & Run

Requiere **Rust 1.89+** (edition 2024):

```bash
# Ejecutar tests (incluye tests reales con archivos MKV/MP4/SRT sintéticos)
cargo test --workspace

# Compilar en modo release (binarios optimizados)
cargo build --workspace --release

# Lanzar la app de escritorio (opcionalmente pasando una carpeta inicial)
cargo run --release --bin muxdesk-gui -- /ruta/a/mis/series
```

### Atajos de teclado en la app / Keyboard Shortcuts

| Atajo / Shortcut | Acción / Action |
|---|---|
| `Ctrl+O` | Abrir carpeta / Open folder |
| `Ctrl+F` | Enfocar buscador instantáneo / Focus instant search |
| `Ctrl+A` | Seleccionar todos los archivos visibles / Select all visible files |
| `F5` / `Ctrl+R` | Re-escanear carpeta actual / Rescan current folder |
| `Ctrl+Shift+S` | Mostrar/ocultar panel de sincronización de subtítulos / Toggle waveform + subtitle sync panel |
| `Space` | Abrir/cerrar Vista previa rápida del archivo activo / Toggle Quick Preview |
| `I` | Marcar inicio del clip en la vista previa / Set clip In marker |
| `O` | Marcar fin del clip en la vista previa / Set clip Out marker |
| `↑` / `↓` | Navegar selección en la tabla (fuera de la vista previa) / Navigate file selection |
| `Esc` | Cerrar vista previa, cancelar escaneo o limpiar filtro / Close preview, cancel scan, or clear filter |
| Arrastrar y soltar / Drag & drop | Abrir carpeta o vídeo soltado / Open dropped folder or video |

---

## Ejemplos de CLI / CLI Usage Examples

```bash
# 1. Comprobar herramientas externas instaladas
muxdesk tools

# 2. Listar perfiles DirectPlay X-Ray integrados
muxdesk profiles

# 3. Escanear una carpeta (cabeceras nativas + caché SQLite + hilos acotados)
muxdesk scan /media/anime
muxdesk scan /media/anime --threads 4
muxdesk scan /media/anime --json
muxdesk scan /media/anime --no-cache --no-recursive

# 4. Evaluar compatibilidad DirectPlay X-Ray
muxdesk check /media/anime --profile vaapi_modest
muxdesk check /media/anime --profile chrome_web --json
muxdesk check /media/anime --profile ./profiles/example-custom.toml

# 5. Previsualizar (DRY-RUN obligatorio) una regla de limpieza por lote
muxdesk apply /media/anime --rule ./rules/anime-es-gl.toml --dry-run

# 6. Aplicar el remux lossless real (2 jobs por defecto, copia .bak por defecto)
muxdesk apply /media/anime --rule ./rules/anime-es-gl.toml --jobs 2
muxdesk apply /media/anime --rule ./rules/anime-es-gl.toml --no-backup --no-recursive

# 7. Aplicar y refrescar Jellyfin tras el lote (config guardada o flags explícitos)
muxdesk apply /media/anime --rule ./rules/anime-es-gl.toml --jellyfin
muxdesk apply /media/anime --rule ./rules/anime-es-gl.toml \
  --jellyfin-url http://localhost:8096 --jellyfin-key TU_API_KEY --jellyfin-library ID

# 8. Sincronizar subtítulo externo (offset manual, auto o DRY-RUN)
muxdesk sync episodio01.mkv episodio01.spa.srt --offset-ms -350
muxdesk sync episodio01.mkv episodio01.spa.srt --auto --dry-run
muxdesk sync episodio01.mkv episodio01.spa.srt --auto --audio-stream 1 --max-search-ms 20000
muxdesk sync episodio01.mkv episodio01.spa.srt --offset-ms 250 --out episodio01.sync.srt

# 9. Desplazar un subtítulo interno sin recodificar
muxdesk sync episodio01.mkv --internal-sub 2 --offset-ms -350
muxdesk sync episodio01.mkv --internal-sub 2 --auto --dry-run

# 10. Exportar un clip con preset (lossless, discord10mb, shorts, vaapi-safe)
muxdesk clip episodio01.mkv --start 00:01:30 --end 00:02:00 \
  --preset lossless --out clip.mkv
muxdesk clip episodio01.mkv --start 90 --end 120 \
  --preset discord10mb --audio-stream 0 --out clip.mp4
muxdesk clip episodio01.mkv --start 00:00:10 --end 00:00:40 \
  --preset shorts --out short.mp4
muxdesk clip episodio01.mkv --start 00:00:10 --end 00:00:40 \
  --preset vaapi-safe --no-hw --out clip.mp4

# 11. Integración con Jellyfin (test y refresh)
muxdesk jellyfin test --url http://localhost:8096 --key TU_API_KEY
muxdesk jellyfin refresh --library ID_BIBLIOTECA

# 12. Medir rendimiento de escaneo frío vs. caliente (caché SQLite)
muxdesk bench /media/anime
```

---

## Hoja de ruta / Roadmap

- [x] **Fase 1 / Phase 1:** Workspace modular, parsers nativos EBML/MP4 + caché SQLite, DirectPlay X-Ray, matcher de episodios/subtítulos, editor por lote con dry-run, remux lossless seguro con progreso/cancelación/rollback, GUI nativa y CLI `muxdesk`.
- [x] **Fase 2 / Phase 2:** Waveform de audio en GPU para sincronizar subtítulos (ajuste por arrastre, `±50 ms`/`±500 ms`, líneas cercanas, subtítulos externos e internos lossless) y **Auto-alinear** (`alass` o correlación integrada de energía de voz).
- [x] **Fase 3 / Phase 3:** Vista previa rápida con `Space`, scrubber de fotogramas GPU, overlay de subtítulo, marcadores `I`/`O`, presets rápidos (`Lossless`, `Discord <10 MB`, `Shorts 9:16`, `H.264 VAAPI safe`) y hook de refresco de librería Jellyfin.

## Licencia / License

[MIT](LICENSE)
