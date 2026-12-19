# Validación en Windows

Fecha: 2026-12-19 · Rama: `feature/servo-engine-spike` · Servo `=0.9.0`

## Resumen honesto

| Qué | Resultado | Dónde |
|---|---|---|
| Compilar Servo 0.9 con MSVC (incluido SpiderMonkey / `mozjs_sys`) | ✅ **Funciona** (~9 min en limpio) | CI, Windows Server 2025 |
| Compilar el navegador `nexus-servo.exe` | ✅ Funciona | CI |
| Pruebas de lógica (pestañas, layout, mensajes, historial, URLs) | ✅ Pasan | CI |
| Workspace completo + prototipo Tauri | ✅ Compila y pasa pruebas (después de agregar `icon.ico`) | CI |
| Renderizado sin ventana (`SoftwareRenderingContext`) | ❌ `RequiredExtensionUnavailable` | CI (VM sin GPU) |
| Renderizado en ventana (`WindowRenderingContext`) | ❌ `RequiredExtensionUnavailable` | CI (VM sin GPU) |
| **Windows 11 en un PC real con GPU** | ⚪ **No probado** | — |

**No se declara soporte de Windows.** Servo compila en Windows, pero todavía no se ha
visto renderizar allí.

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

## Causa del fallo de renderizado

surfman (la capa OpenGL de Servo) necesita extensiones de OpenGL que el OpenGL básico de
Windows (GDI, software, versión 1.1) no tiene. La VM del runner no tiene GPU ni driver
OpenGL de fabricante, así que tanto el contexto por software como el de ventana fallan
al crearse. Ni Nexus ni la compilación tienen la culpa.

En Linux el mismo problema se resuelve con Mesa (llvmpipe), que viene en el sistema.

## Cambios hechos para Windows

- `apps/desktop/icons/icon.ico` (prototipo Tauri).
- `surfman::declare_surfman!()` en `apps/desktop-servo/src/main.rs`: exporta
  `NvOptimusEnablement` y `AmdPowerXpressRequestHighPerformance` para que las laptops
  con dos GPU usen la dedicada. surfman avisaba de esto en los registros.
- El CI corre primero lo de Servo, y en Windows ya **no** usa `continue-on-error`:
  el job de Windows se queda en rojo hasta verificar el renderizado.

## Opciones para verificar el renderizado

1. **Probar en un PC con Windows 11 y GPU** (la verificación que de verdad cuenta):
   ```powershell
   rustup default stable-x86_64-pc-windows-msvc
   cargo test -p nexus-engine-servo -p nexus-desktop-servo --features nexus-engine-servo/servo,nexus-desktop-servo/servo
   cargo run -p nexus-desktop-servo --features servo -- https://servo.org --screenshot ventana.png
   ```
2. **Mesa llvmpipe en el CI** (OpenGL por software, como en Linux). Implica descargar
   en el runner binarios de terceros (por ejemplo, de `pal1000/mesa-dist-win`) y poner sus
   DLL junto a los `.exe` de prueba. **Bloqueado a la espera de que el dueño lo apruebe**:
   no se agrega sin permiso explícito.
3. Un runner con GPU (de pago o propio).

## Pendiente en Windows (después de que renderice)

- Comprobar el DPI (125 %, 150 %) y mover la ventana entre monitores.
- Escritura con IME y teclados con teclas muertas (por ejemplo, español).
- Firmar y empaquetar el instalador.
