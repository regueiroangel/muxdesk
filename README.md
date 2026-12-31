# muxdesk

[English](README.en.md)

Descubre qué vídeos va a recodificar tu servidor y limpia sus pistas en lote, sin perder calidad.

Recodificar es volver a comprimir el vídeo o el audio mientras lo ves. Gasta mucho procesador y puede dar tirones.

![Interfaz de muxdesk con la vista de lote](assets/screenshots/batch.png)

## El problema

Un vídeo da tirones o el procesador del servidor se pone al 100 % porque el televisor no puede reproducirlo tal como está. Muchos archivos traen seis pistas de audio con el idioma equivocado por defecto. Otros tienen los subtítulos desincronizados. Hoy en día hay que juntar varias herramientas para arreglarlo.

## Qué puedes hacer

- **Ver qué se reproduce directamente.** Elige un perfil de dispositivo y mira qué archivos se reproducen sin cambios y cuáles no, con el motivo en la ficha de cada archivo. Las razones salen del perfil elegido.

  ![Ficha de detalle con el motivo de compatibilidad](assets/screenshots/details.png)

- **Limpiar pistas en lote.** Quita pistas, cambia idiomas y marcas, reordena y añade subtítulos externos sin recodificar. Ves una vista previa de cada cambio y, al aplicar, se guarda una copia `.bak` y puedes deshacer.

- **Alinear subtítulos con el audio.** Ajusta el desfase de un subtítulo con la forma de onda: arrastra la franja de subtítulos o usa la auto-alineación. Antes de guardar ves las líneas cercanas y el desplazamiento que se va a aplicar.

  ![Panel de forma de onda y subtítulos](assets/screenshots/sync.png)

- **Previsualizar y exportar un clip.** Abre la vista previa, marca el inicio y el fin y exporta el fragmento. Puedes copiar las pistas tal cual o usar un preset para cambiar el formato o el tamaño.

  ![Vista previa y exportación de clips](assets/screenshots/preview.png)

## Seguridad

- Nada cambia hasta que pulsas aplicar. Antes ves el plan con todos los cambios, también con `--dry-run` en la línea de comandos. `apply` sin `--yes` pide confirmación.
- El original solo se sustituye después de comprobar el archivo nuevo: que existe, no está vacío y tiene las pistas esperadas.
- Por defecto se guarda una copia `.bak` junto al original. Se puede desactivar con `--no-backup` o desde la interfaz. Desde la interfaz puedes deshacer el último lote.
- Si el original cambia mientras se prepara el remux o justo antes de sustituirlo, se rechaza la operación y no se toca el archivo.

## Instalación y compilación

No hay binarios ni paquetes publicados. Se compila desde el código fuente.

Necesitas Rust 1.99.1, que fija `rust-toolchain.toml`, y Cargo. Para aplicar cambios, previsualizar y exportar clips hace falta `ffmpeg`. `mkvmerge` y `alass` son opcionales; si están instalados, se usan para remuxar MKV y para la auto-alineación de subtítulos.

Desde la raíz del proyecto:

```bash
cargo build --workspace --release
./target/release/muxdesk-gui
./target/release/muxdesk --help
```

## Línea de comandos

Los binarios quedan en `target/release/`. Si no los tienes en el `PATH`, usa `./target/release/muxdesk`.

`rules/anime-es-gl.toml` y `profiles/example-custom.toml` son ejemplos. Cámbialos o copia su formato para tus propios casos.

```bash
# Ver herramientas disponibles y perfiles de compatibilidad
muxdesk tools
muxdesk profiles

# Escanear una carpeta y comprobar la compatibilidad con un perfil
muxdesk scan ~/Vídeos --threads 4
muxdesk check ~/Vídeos --profile vaapi_modest
muxdesk check ~/Vídeos --profile ./profiles/example-custom.toml

# Ver el plan sin tocar nada y aplicarlo después
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml --dry-run
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml
muxdesk apply ~/Vídeos --rule ./rules/anime-es-gl.toml --yes

# Ajustar un subtítulo externo
muxdesk sync ~/Vídeos/sintel.mkv ~/Vídeos/sintel.srt --offset-ms -350 --out ~/Vídeos/sintel.sync.srt
muxdesk sync ~/Vídeos/sintel.mkv ~/Vídeos/sintel.srt --auto --dry-run

# Exportar un clip
muxdesk clip ~/Vídeos/sintel.mkv --start 00:00:01 --end 00:00:03 --preset lossless --out ~/Vídeos/clip.mkv
```

## Rendimiento y tamaño

En un disco NVMe, con 2.000 archivos MKV ya en la caché del sistema, el escaneo con la línea de comandos tarda 0,03 s y usa 16 MB de memoria como máximo. El binario de línea de comandos ocupa 1,8 MB y la aplicación de escritorio unos 10 MB.

## Límites

- Solo está probado en Linux (Fedora). Windows y macOS no se han probado.
- El uso de `mkvmerge` y `alass` todavía no está probado.
- La interfaz está solo en español.
- Los veredictos de compatibilidad salen de los perfiles, no de consultar el dispositivo real. Si tu televisor o reproductor se comporta distinto, ajusta el perfil.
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
