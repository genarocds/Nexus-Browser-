# Validación en Windows

Fecha: 2026-12-19 · Rama: `feature/servo-engine-spike` · Servo `=0.9.0`

## Resumen honesto

| Qué | WGL (por defecto) | ANGLE (feature `angle`) |
|---|---|---|
| Compilar Servo 0.9 con MSVC (incluido SpiderMonkey) | ✅ ~9 min | ✅ ~8 min (compila ANGLE desde el código fuente) |
| Pruebas de lógica | ✅ | ✅ |
| Renderizado sin ventana (`headless.rs`: píxeles, clic, teclado, rueda) | ❌ `RequiredExtensionUnavailable` | ✅ **pasa** |
| Navegador completo (`browser.rs`: interfaz, pestañas, historial, tamaño) | ❌ `RequiredExtensionUnavailable` | ✅ **pasa** |
| `nexus-servo.exe` con ventana + captura | ❌ no inicia | ✅ **exit code 0, captura guardada** |
| Workspace completo + prototipo Tauri | ✅ | ✅ |
| **Windows 11 Pro 23H2, Intel Iris Xe (PC real)** | ✅ **todo pasa** (pruebas + ventana con servo.org por HTTPS) | ⚪ no compiló: faltaba LLVM (`libclang`) |

Todo esto se verificó en el CI (Windows Server 2025, VM sin GPU), ejecución
`50523204876` del 2026-12-19. La imagen de la captura está en el artefacto
`windows-evidence` de esa ejecución en GitHub.

**Conclusión:** Nexus funciona en **Windows 11 real** con **WGL** (el modo por defecto) en un
PC con Intel Iris Xe, verificado el 2026-12-29. En máquinas sin `WGL_NV_DX_interop` (VM sin
GPU, como el CI) funciona con **ANGLE**.

## Prueba en un PC real con Windows 11 (2026-12-29)

- Equipo: Windows 11 Pro 10.0.22631 (23H2), GPU **Intel Iris Xe** (driver 30.0.101.3111).
- Herramientas: Rust 1.101.0 (`x86_64-pc-windows-msvc`), Visual Studio Build Tools 2022, Git 2.56.
- Commit probado: `2635a18`. Script: `prueba-nexus.ps1` (WGL y ANGLE, con registros).

| Paso | Resultado |
|---|---|
| `cargo test` con Servo (WGL) | ✅ 3 de lógica + `servo_renderiza_y_recibe_entrada` + `navegador_completo_con_servo` pasan (10.2 min, primera compilación) |
| `nexus-servo.exe` con ventana | ✅ captura guardada |
| Uso manual | ✅ servo.org carga por HTTPS, con candado "Segura", pestaña y título en la ventana. Se nota **algo lento** |
| ANGLE | ❌ `mozangle`: `Unable to find libclang` (LLVM no estaba instalado) |

La lentitud es esperable: la prueba usó una compilación **debug** (sin optimizar), y Servo es
mucho más lento así. La siguiente comparación debe hacerse con `--release`.

**Scroll con la rueda del ratón (corregido el 2026-12-29):** en el PC real la rueda casi no
movía la página. Causa: Nexus pasaba a Servo los deltas en "líneas" (1 por paso de rueda)
sin convertirlos; Servo los espera ya multiplicados por 76 px (ver `examples/winit_minimal.rs`).
Ahora se convierten en `nexus-engine-servo` (`WHEEL_LINE_HEIGHT`), y `headless.rs` comprueba
que 3 pasos bajan al menos 228 px (con el error bajaban 3 px).

## Entorno probado

Runner `windows-latest` de GitHub Actions (`.github/workflows/servo.yml`):

- SO: **Microsoft Windows Server 2025 Datacenter**, versión 10.0.26100, build 26100.
  Es el mismo núcleo que Windows 11 24H2, pero **no es Windows 11**.
- GPU: **Microsoft Hyper-V Video** (sin aceleración 3D: es una máquina virtual).
- Rust: `rustc 1.100.1`, host `x86_64-pc-windows-msvc` (toolchain MSVC ✅).
- Visual Studio: **Visual Studio Enterprise 2026**, versión 18.13 (C++ Build Tools ✅).
- `clang 20.1.8`.

## Resultados detallados

### 1. Toolchain MSVC y Build Tools
✅ `rustup` usa `x86_64-pc-windows-msvc`. `vswhere` encuentra VS 2026 con C++.

### 2. `mozjs` (SpiderMonkey) precompilado
✅ `mozjs_sys 153.8.0` compiló y enlazó sin compilar SpiderMonkey desde el código
fuente. La compilación completa de Servo + Nexus tardó **9 min 06 s**.

### 3. `cargo test -p nexus-engine-servo -p nexus-desktop-servo --features ...`

```
nexus_desktop_servo (lógica)       3 passed
browser.rs  navegador_completo_con_servo   FAILED
  Engine("SoftwareRenderingContext: RequiredExtensionUnavailable")
headless.rs servo_renderiza_y_recibe_entrada FAILED
  Engine("SoftwareRenderingContext: RequiredExtensionUnavailable")
```

### 4. `nexus-servo.exe` con ventana

```
exit code: 1
[nexus] no se pudo iniciar Servo: error de motor: ventana: RequiredExtensionUnavailable
SIN CAPTURA
```

### 5. Prototipo Tauri
Antes fallaba: `icons/icon.ico not found; required for generating a Windows Resource
file during tauri-build`. Se agregó `apps/desktop/icons/icon.ico`. Ahora el workspace
compila y pasa sus pruebas en Windows.

## Segundo PC con Windows (2026-12-30)

- Compilación **release** (`cargo build --release -p nexus-desktop-servo --features servo`).
- Resultado del dueño: **funciona y va rápido**; el scroll con la rueda funciona (con el arreglo de 76 px).
- Requisito que faltaba documentar: **Python 3** en el PATH. Sin él, `stylo` falla al compilar con
  `Can't find python (tried python.exe)`. Instalar con `winget install --id Python.Python.3.12 -e`
  y apagar los alias `python.exe`/`python3.exe` de la Microsoft Store si están activos.

## Por qué WGL falla y ANGLE funciona

- surfman (la capa OpenGL de Servo) con **WGL** solo crea el dispositivo si el driver tiene
  la extensión **`WGL_NV_DX_interop`** (`surfman-0.14.0/src/wgl/device.rs`, línea 181).
  Los drivers de NVIDIA, AMD e Intel la tienen. El OpenGL básico de Windows (GDI) no.
- **Mesa llvmpipe** (OpenGL por software, aprobado por el dueño y probado el 2026-12-19)
  **tampoco** la tiene: el error fue el mismo. Se quitó del CI.
- **ANGLE** traduce OpenGL ES a **Direct3D 11**. Windows siempre tiene D3D11, incluso sin GPU
  (con su renderizador por software WARP). Servo 0.9 lo activa con su feature `no-wgl`,
  que compila ANGLE desde el código fuente con el crate oficial `mozangle`.

## Cómo compilar con ANGLE

```powershell
cargo run -p nexus-desktop-servo --features angle -- https://servo.org
```

- ANGLE genera `libEGL.dll` y `libGLESv2.dll` en `target\debug\build\mozangle-*\out\`.
  **Tienen que estar junto al `.exe`** (el CI las copia; ver `.github/workflows/servo.yml`).
- Con Visual Studio 2026 (MSVC 14.52) y un clang anterior al 22, bindgen falla con
  `STL1000: Unexpected compiler version, expected Clang 22 or newer`. Se resuelve con:
  ```powershell
  $env:BINDGEN_EXTRA_CLANG_ARGS = "-D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH"
  ```

## Decisión pendiente: ¿WGL o ANGLE para la versión de Windows?

| | WGL | ANGLE |
|---|---|---|
| Funciona en PCs sin `WGL_NV_DX_interop` (VM, escritorio remoto, drivers viejos) | No | Sí |
| DLL extra junto al `.exe` | No | Sí (~12 MB) |
| Compilación | Más rápida | +ANGLE desde el código fuente |

Recomendación: **ANGLE por defecto en Windows**, porque funciona en más equipos.
Primero hay que probar los dos en un Windows 11 real con GPU.

## MVP-003 (2026-12-30): qué está validado y qué no

En esta fase **no hubo acceso a un PC con Windows** (solo al CI). No se afirma nada que no se
haya visto funcionar.

| Qué | Estado |
|---|---|
| Compilación MSVC + pruebas automáticas con ANGLE (CI sin GPU) | Se valida en el CI de la rama `feature/mvp-003-browser-completion` |
| WGL en Windows 11 con GPU física | ✅ 2026-12-29 (Intel Iris Xe), fases 1–7a. **Sin repetir** para MVP-003 |
| ANGLE en un PC real (con `libEGL.dll` y `libGLESv2.dll` junto al `.exe`) | ❌ Sin probar (en el primer PC faltaba LLVM) |
| Release en PC real | ✅ Segundo PC, 2026-12-30 (rápido, rueda bien). Sin medir números |
| DPI 125 % / 150 %, mover entre monitores | ❌ Sin probar |
| Teclado español (´ + a, Alt+164, AltGr+2 = @) | ❌ Sin probar a mano (sí en pruebas automáticas) |
| Diálogos, `<select>`, menú, color, archivos (diálogo nativo) | ❌ Sin probar a mano |
| `target=_blank`, `window.open`, tooltips | ❌ Sin probar a mano |

### Lista para probar en el PC (MVP-003)

Compilar `cargo build --release -p nexus-desktop-servo --features servo` (WGL) y, aparte, con
`--features angle` copiando las dos DLL de `target\release\build\mozangle-*\out` junto al `.exe`.
En cada uno:

1. `nexus-servo.exe --bench https://example.org` → anotar `interfaz_ms` y `carga_total_ms`
   (la memoria sale `n/d` en Windows: mirarla en el Administrador de tareas).
2. Cambiar el tamaño de la ventana y la escala de Windows (100 → 125 → 150 %).
3. Escribir en un buscador: `ñandú`, `á` con ´ + a, Alt+164, AltGr+2 (`@`), AltGr+E (`€`).
4. Rueda, clic derecho sobre un enlace → "Abrir enlace en pestaña nueva", cerrar con Ctrl+W
   (debe volver a la pestaña de origen).
5. Una lista desplegable, un `<input type=color>` y un botón de subir archivo (diálogo de Windows).
6. Un enlace con `target="_blank"`; pasar el ratón sobre los botones de la barra (tooltip).

## Pendiente en Windows (después de que renderice)

- Comprobar el DPI (125 %, 150 %) y mover la ventana entre monitores.
- Escritura con IME y teclados con teclas muertas (por ejemplo, español).
- Firmar y empaquetar el instalador.
