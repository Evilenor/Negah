> [!IMPORTANT]
> **2 de enero de 2027:** Hoy ha comenzado la guerra en Irán. Si no publicamos nuevas actualizaciones, sepan que lo más probable es que me hayan cortado internet o que no tenga acceso a internet. El proyecto no ha sido abandonado.

<div align="center">

<img src="assets/negah.png" width="112" alt="Icono de Negah">

# Negah · نگاه

[English](README.md) · [فارسی](README.fa.md) · [简体中文](README.zh-CN.md) · **Español**

**El sustituto privado e instantáneo de Fotos de Windows, escrito en Rust puro.**

Visor y editor de fotos y vídeos para Windows 11. [♥ Apoyar](https://the-evilenor.vercel.app/support)

[![Build](https://img.shields.io/github/actions/workflow/status/Evilenor/Negah/build.yml?branch=main&style=flat-square&label=build)](https://github.com/Evilenor/Negah/actions/workflows/build.yml)
[![Donate](https://img.shields.io/badge/%E2%99%A5%20donate-keep%20it%20free-ff4d6d?style=flat-square)](https://the-evilenor.vercel.app/support)

### [⬇ Descargar la última versión](https://github.com/Evilenor/Negah/releases/latest)

<img src="docs/media/demo.webp" width="900" alt="Demostración: navegación, zoom, filtros y GIF fotograma a fotograma">

</div>

**Negah** (en persa **نگاه**, se pronuncia *neh-GAH*) significa «mirada».

## Por qué Negah

- **Privado por diseño:** no envía nada sobre ti ni tus archivos; solo se conecta cuando buscas actualizaciones o aceptas una. No guarda ninguna lista de los archivos abiertos ni volcados de errores. Para reanudar vídeos solo conserva una huella cifrada y el momento, sin nombres, y se puede desactivar.
- **Abre casi todo:** formatos de imagen comunes y modernos, RAW de cámara, SVG y decenas de contenedores de vídeo.
- **Un reproductor de verdad:** subtítulos del propio archivo o junto a él, en cualquier idioma, con tu tipo de letra, tamaño y color. Los vídeos continúan donde los dejaste y en pantalla completa las flechas saltan adelante y atrás. ¿Entra alguien? Un botón oculto en la esquina superior derecha lo cierra todo: lleva el puntero allí y haz clic. En la esquina superior izquierda están las herramientas: ajustes, aspecto de los subtítulos, abrir un archivo, llenar la pantalla (Z) y pausar y minimizar (B).
- **Pensado para imágenes en movimiento:** pausa un GIF, APNG o WebP animado y avanza o retrocede fotograma a fotograma; también clips cortos sin sonido (con FFmpeg).
- **Tamaño coherente:** todo se ajusta a la ventana; con `1` ves los píxeles reales.
- **Un editor de verdad, todo local:** Enhance con un clic, eliminación de objetos, corrección de manchas, luz y color, filtros, recorte, anotaciones y tamaño, en tu PC y en Rust puro.
- **Instantáneo:** un ejecutable nativo de menos de 10 MB (unos 4 MB de descarga) que decodifica por adelantado las imágenes vecinas.
- **Rust puro:** el visor y la vista previa del Explorador están escritos por completo en Rust. Sin Electron, sin .NET, sin servicios en segundo plano.
- **Sustituye a Fotos de Windows:** ver, presentación, recortar, ajustar, filtros, anotar, redimensionar e imprimir. No tiene biblioteca de fotos, sincronización en la nube, herramientas de IA ni recorte de vídeo.

| Explorar | Editar |
|---|---|
| ![Tema oscuro](docs/media/main.webp) | ![Panel de filtros](docs/media/edit.webp) |

## El editor

Pulsa **E** sobre cualquier foto. Todo lo siguiente se procesa **en tu PC, en Rust puro**: sin nube, sin cuenta y sin subir nada. Ves una vista previa en directo y al guardar se genera la imagen a resolución completa.

### Enhance con un clic

![Un atardecer velado antes y después de un clic en Enhance](docs/media/enhance.webp)

Una foto plana o velada recupera profundidad con un clic. Enhance fija los puntos negro y blanco, corrige con suavidad las dominantes de color, aclara los tonos medios, añade contraste local y nitidez y aviva los colores apagados, mientras los fondos oscuros siguen oscuros. No es un modelo de IA, así que no inventa detalles. Usa **Undo** o mantén **Compare** para ver el original.

### Eliminar objetos y corregir manchas

![Un globo sobre un bosque con niebla antes y después de eliminarlo](docs/media/remove.webp)

Pinta sobre lo que no quieres y Negah reconstruye la zona a partir de su entorno con PatchMatch multiescala (Barnes et al.) y votación coherente de parches (Wexler et al.), escritos desde cero en Rust. Para manchas pequeñas basta un clic con **Spot heal**. Los patrones regulares marcados, como los reflejos a rayas, pueden dejar algún rastro.

### El resto de herramientas

| Herramienta | Qué ofrece |
|---|---|
| **Luz y color** | Exposición, brillo, contraste, altas luces, sombras, saturación, calidez, matiz, viñeta |
| **Filtros** | Vivid, Warm, Cool, Soft, Mono, Noir, Sepia, con intensidad ajustable |
| **Recorte** | Libre o con proporciones fijas, enderezado hasta 45°, giro y volteo |
| **Anotaciones** | Lápiz y resaltador en seis colores |
| **Tamaño y exportación** | Remuestreo Lanczos; JPEG, PNG, WebP sin pérdida, BMP o TIFF, con estimación del tamaño |
| **Red de seguridad** | Deshacer y rehacer, mantener para comparar, guardar como archivo nuevo |

Las próximas versiones traerán más herramientas y mejoras de edición. Las ideas son bienvenidas en [Issues](https://github.com/Evilenor/Negah/issues).

## Instalación

1. Descarga `Negah-<versión>-windows-x64.zip` desde [Releases](https://github.com/Evilenor/Negah/releases/latest).
2. Descomprímelo en una carpeta que vayas a conservar.
3. Ejecuta `negah.exe`. La pantalla de bienvenida permite hacerlo tu visor predeterminado y elegir el aspecto (después: **⋯ → Settings → Set as default**). Negah también añade **Open with Negah** y **Open privately with Negah** al menú contextual del Explorador (selecciona varios archivos para una sola lista de reproducción); en **Settings → Windows** eliges cuáles aparecen (en fotos, vídeos o ambos) o las quitas. En el menú estándar de Windows 11 aparecen en **Show more options**.

Los programas llevan la firma de The Evilenor y un sello de tiempo. El certificado es autofirmado, así que Windows no reconoce al editor y SmartScreen todavía puede advertirte. Comprueba la descarga con `SHA256SUMS.txt` y elige **More info → Run anyway**. Para ver quién firmó, ejecuta `(Get-AuthenticodeSignature .\negah.exe).SignerCertificate.Thumbprint`: debe mostrar `EB74387CDDAA66B1AD330F219F523C8F09ED5009`.

FFmpeg es opcional (recomendado) para AC3/DTS, ProRes, FLV y más:

```powershell
winget install --id Gyan.FFmpeg -e
```

## Atajos principales

`← →` anterior/siguiente (fotogramas si la animación está en pausa) · `Espacio` reproducir/pausar · `,` `.` fotograma · `0` ajustar · `1` tamaño real · `F11` pantalla completa · `E` editar · `I` información · `C` subtítulos · `[` `]` ajustar su tiempo · `← →` saltan en un vídeo a pantalla completa

## Privacidad

El modo «Maximum privacy» quita imprimir, compartir, copiar y similares, oculta la ventana de capturas y pantallas compartidas, y elimina ubicación y datos de cámara de las copias guardadas. No controla los rastros del propio Windows. Más en [PRIVACY.md](PRIVACY.md).

## Actualizaciones y apoyo

Abre **⋯ → About Negah** (o pulsa F1) y elige **Check for updates**. Si hay una versión nueva, Negah pregunta primero; **Update now** la descarga, verifica su firma y la instala, y basta con reiniciar. Nada se descarga sin tu permiso.

Negah es gratuito y de código abierto. Si te resulta útil, puedes apoyarlo con criptomonedas o la moneda que prefieras en la [página de apoyo](https://the-evilenor.vercel.app/support), o pulsando el corazón de la barra de título.

## Compilar

```powershell
git clone https://github.com/Evilenor/Negah.git
cd Negah
cargo build --release
```

Interfaz en inglés. Probado en Windows 11 x64; Linux no está soportado. Licencia: [MIT](LICENSE).
