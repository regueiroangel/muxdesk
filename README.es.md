# muxdesk

<img src="assets/icon/muxdesk.svg" width="96" align="right" alt="">

[English](README.md)

Descubre qué vídeos va a recodificar tu servidor y limpia sus pistas en lote, sin perder calidad.

Recodificar es volver a comprimir el vídeo o el audio mientras lo ves. Gasta mucho procesador y puede dar tirones.

![Interfaz de muxdesk con la vista de lote](assets/screenshots/es/batch.png)

## El problema

Un vídeo da tirones o el procesador del servidor se pone al 100 % porque el televisor no puede reproducirlo tal como está. Muchos archivos traen seis pistas de audio con el idioma equivocado por defecto. Otros tienen los subtítulos desincronizados. Hoy en día hay que juntar varias herramientas para arreglarlo.

## Qué puedes hacer

- **Ver qué se reproduce directamente.** Elige un perfil de dispositivo y mira qué archivos se reproducen sin cambios y cuáles no, con el motivo en la ficha de cada archivo. Las razones salen del perfil elegido.

  ![Ficha de detalle con el motivo de compatibilidad](assets/screenshots/es/details.png)

- **Limpiar pistas en lote.** Quita pistas, cambia idiomas y marcas, reordena y añade subtítulos externos sin recodificar. Ves una vista previa de cada cambio y, al aplicar, se guarda una copia `.bak` y puedes deshacer.

- **Arreglar lo que el veredicto permita.** `muxdesk fix` convierte el veredicto en un plan: añade una pista de audio que el equipo reproduce (AAC o AC3) junto a la original, cambia los subtítulos de imagen por uno de texto cuando lo hay en el archivo o junto a él, y pasa MKV/WebM a MP4 cuando no se pierde ninguna pista. Lo que obligaría a recodificar el vídeo solo lo avisa.

- **Alinear subtítulos con el audio.** Ajusta el desfase de un subtítulo con la forma de onda: arrastra la franja de subtítulos o usa la auto-alineación. Antes de guardar ves las líneas cercanas y el desplazamiento que se va a aplicar.

  ![Panel de forma de onda y subtítulos](assets/screenshots/es/sync.png)

- **Previsualizar y exportar un clip.** Abre la vista previa, marca el inicio y el fin y exporta el fragmento. Puedes copiar las pistas tal cual o usar un preset para cambiar el formato o el tamaño.

  ![Vista previa y exportación de clips](assets/screenshots/es/preview.png)

## Seguridad

- Nada cambia hasta que pulsas aplicar. Antes ves el plan con todos los cambios, también con `--dry-run` en la línea de comandos. `apply` sin `--yes` pide confirmación.
- El original solo se sustituye después de comprobar el archivo nuevo: que existe, no está vacío y tiene las pistas esperadas.
- Por defecto se guarda una copia `.bak` junto al original. Se puede desactivar con `--no-backup` o desde la interfaz. Deshaz el último lote desde la interfaz, o cualquiera con `muxdesk undo`; el menú ⋯ también restaura los originales o libera el espacio de las copias `.bak`, incluidas las que dejaron la CLI o un agente de IA.
- Si el original cambia mientras se prepara el remux o justo antes de sustituirlo, se rechaza la operación y no se toca el archivo.

## Instalación

Descarga desde [Releases](https://github.com/regueiroangel/muxdesk/releases).

| Archivo | Para |
| --- | --- |
| `muxdesk-0.1.2-windows-x86_64.zip` | Windows 10/11: aplicación de escritorio y línea de comandos |
| `muxdesk-0.1.2-linux-x86_64.tar.gz` | Linux: aplicación de escritorio y línea de comandos (glibc 2.35 o posterior) |
| `muxdesk-cli-0.1.2-linux-x86_64.tar.gz` | Servidores y NAS: solo línea de comandos, estático, sin dependencias |
| `muxdesk-cli-0.1.2-linux-aarch64.tar.gz` | Lo mismo para ARM64 (Raspberry Pi 4/5 con sistema de 64 bits, NAS ARM) |

- **Windows:** descomprime y abre `muxdesk-gui.exe`. El programa no está firmado, así que SmartScreen puede preguntar la primera vez.
- **Linux:** descomprime y ejecuta `./install.sh`. Se instala para tu usuario en `~/.local`; `./install.sh --uninstall` lo quita.
- **Servidor:** descomprime y copia `muxdesk` a una carpeta de tu `PATH`. Mira [muxdesk en un servidor](docs/server.md) (en inglés).

Para mirar y comprobar no hace falta nada más. Para aplicar cambios, previsualizar y exportar clips, instala `ffmpeg` (Windows: `winget install Gyan.FFmpeg`). `mkvmerge` y `alass` son opcionales: si están instalados, se usan para remuxar MKV y alinear subtítulos.

La interfaz sigue el idioma del sistema, español o inglés. Cámbialo en el menú ⋯, con `--lang` en la línea de comandos o con `MUXDESK_LANG`. La aplicación de escritorio `muxdesk-gui` también acepta `--lang es|en` y una carpeta o un solo vídeo para abrir al arrancar.

### Compilar desde el código

Necesitas Rust 1.99.1, que fija `rust-toolchain.toml`.

```bash
cargo build --workspace --release
./target/release/muxdesk-gui
./target/release/muxdesk --help
```

## Línea de comandos

`rules/anime-es-gl.toml` y `profiles/example-custom.toml` son ejemplos. Cámbialos o copia su formato para tus propios casos.

```bash
# Ver herramientas disponibles y perfiles de compatibilidad
muxdesk tools
muxdesk profiles

# Escanear una carpeta, o un solo archivo, y comprobar la compatibilidad con un perfil
muxdesk scan ~/Vídeos --threads 4
muxdesk check ~/Vídeos --profile vaapi_modest
muxdesk check ~/Vídeos --profile ./profiles/example-custom.toml
muxdesk check ~/Vídeos/peli.mkv --profile chrome_web

# En una biblioteca grande, quédate con los veredictos que te interesan
muxdesk check ~/Vídeos --only transcode,direct_stream --limit 20
muxdesk check ~/Vídeos --summary
muxdesk check ~/Vídeos --fail-on-transcode --summary   # código 1 si algo va a recodificar

# Quitar subtítulos de imagen, meter el .srt que coincida y dejar dos idiomas de audio
muxdesk apply ~/Vídeos --drop-image-subs --embed-subs --keep-audio es,en --dry-run
muxdesk apply ~/Vídeos --drop-image-subs --embed-subs --keep-audio es,en

# Un plan a partir del veredicto de un perfil, arreglando lo que se pueda sin recodificar
muxdesk fix ~/Vídeos/peli.mkv --profile apple_tv_4k --dry-run
muxdesk fix ~/Vídeos --profile apple_tv_4k

# Añadir una pista de audio convertida (aac o ac3) junto a la original, en una carpeta entera
muxdesk apply ~/Vídeos --add-audio aac --dry-run
muxdesk apply ~/Vídeos --add-audio aac

# Lo que Jellyfin está reproduciendo ahora mismo y por qué lo recodifica
muxdesk jellyfin sessions
muxdesk jellyfin sessions --map /media=/mnt/media

# Volver a los originales
muxdesk undo ~/Vídeos

# Ver las copias .bak y podarlas cuando ya no las necesites
muxdesk backups ~/Vídeos
muxdesk backups ~/Vídeos --prune --dry-run
muxdesk backups ~/Vídeos --prune --yes

# Lo mismo con un archivo de reglas
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml --dry-run
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml --yes

# Ajustar un subtítulo externo
muxdesk sync ~/Vídeos/sintel.mkv ~/Vídeos/sintel.srt --offset-ms -350 --out ~/Vídeos/sintel.sync.srt
muxdesk sync ~/Vídeos/sintel.mkv ~/Vídeos/sintel.srt --auto --dry-run

# Exportar un clip
muxdesk clip ~/Vídeos/sintel.mkv --start 00:00:01 --end 00:00:03 --preset lossless --out ~/Vídeos/clip.mkv
```

Todos los comandos aceptan `--json`, así que los scripts y los agentes pueden leer la salida. `muxdesk jellyfin status` muestra la configuración guardada sin enseñar la clave, y `muxdesk jellyfin sessions` muestra lo que el servidor está reproduciendo ahora mismo: los motivos de recodificación que da el propio Jellyfin junto al veredicto que muxdesk da al mismo archivo. Si Jellyfin corre en Docker o en otra máquina, `--map RUTA_SERVIDOR=RUTA_LOCAL` le dice dónde está el archivo en tu lado.

## Agentes de IA y MCP

`muxdesk mcp` arranca un servidor MCP integrado en stdio: once herramientas, sin dependencias, nada que instalar. Un agente puede apuntar a tu equipo o, por SSH, a tu servidor:

```json
{ "mcpServers": { "muxdesk": { "command": "muxdesk", "args": ["mcp"] } } }
```

En remoto: `"command": "ssh", "args": ["usuario@servidor", "muxdesk", "mcp"]`.

`apply` es una vista previa por defecto y solo toca archivos cuando el agente confirma. Los fragmentos de configuración para Claude Desktop, Claude Code, Codex, OpenCode y T3 Code, la tabla de herramientas y el flujo seguro están en [muxdesk para agentes de IA](docs/agents.md) (en inglés), y hay una Agent Skill lista para instalar en `skills/muxdesk/SKILL.md`.

La aplicación de escritorio sigue ahí para cuando la quieras: mirar la biblioteca a la vista, arrastrar el desfase del subtítulo sobre la forma de onda o exportar un clip rápido es más fácil a ojo.

## Velocidad

muxdesk lee solo las cabeceras de cada archivo, con sus propios lectores de MKV y MP4, en vez de lanzar `ffprobe` una vez por vídeo.

187 vídeos reales (337 GB) en un servidor doméstico: Intel i3-3110M de 2012, 4 hilos, disco duro.

| Leer todos los archivos | muxdesk | `ffprobe`, uno a uno | `ffprobe`, de 4 en 4 |
| --- | --- | --- | --- |
| Ya en la caché del sistema | **0,03 s** | 28 s | 13 s |
| Primera lectura del disco duro | **8 s** | 38 s | 18 s |

Limpiar es copiar las pistas, así que el ritmo lo marca el disco: quitar el subtítulo de imagen y meter el de texto en 8 episodios de 2 GB (16 GB) tardó 2 minutos en un portátil con disco NVMe.

La línea de comandos es un solo archivo de 2 MB y la aplicación de escritorio ocupa unos 10 MB. Mide tu biblioteca con `muxdesk bench <carpeta>`.

## Límites

- La versión de Windows pasa las pruebas automáticas en Windows, pero la aplicación de escritorio solo se ha usado a mano en Linux (Fedora). No hay versión para macOS.
- La alineación con `alass` todavía no está probada.
- Los veredictos de compatibilidad salen de los perfiles, no de consultar el dispositivo real. Si tu televisor o reproductor se comporta distinto, ajusta el perfil.
- Los perfiles de dispositivo salen de documentos de los fabricantes y de los clientes oficiales de Jellyfin. La fuente de cada valor está en [las notas de los perfiles](docs/dev/device-profiles.md) (en inglés). No se han probado en equipos reales. El límite de bitrate es un máximo que documenta el fabricante y se compara con el bitrate medio del archivo, así que un archivo puede tener picos por encima.
- Si el problema es el propio vídeo, por ejemplo HEVC de 10 bits en un equipo que no lo admite, muxdesk te lo dice pero no lo convierte. Sí puede quitar o cambiar las pistas de audio y subtítulos que obligan a recodificar.
- No es un reproductor y no repara archivos dañados. Solo recodifica al exportar un clip con un formato que lo necesite.

## Workspace, pruebas y licencia

```text
crates/core   motor: escaneo, perfiles, reglas y remux
crates/cli    binario de línea de comandos (muxdesk)
crates/app    aplicación de escritorio (muxdesk-gui)
```

Pruebas:

```bash
cargo test --workspace
```

Licencia: MIT. Consulta [LICENSE](LICENSE).
