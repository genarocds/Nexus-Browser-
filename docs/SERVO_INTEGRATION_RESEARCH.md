# Servo integration research (spike)

Branch: `feature/servo-engine-spike` · Date: 2026-12-18 · Servo version: **0.9.0** (crates.io)

## Summary

| Question | Answer |
|---|---|
| Can Nexus use Servo 0.9 from crates.io? | **Yes. Verified on Linux x86_64**: it compiles, renders and passes a pixel test. |
| Selected integration method | **Direct embedding** of the `servo` crate, isolated in `nexus-engine-servo`. |
| Tauri + Servo runtime? | Rejected for now (details below). |
| Is the current Tauri app Servo? | **No.** It uses the system WebView (WebKitGTK on Linux, WebView2 on Windows). It stays as the working prototype until the Servo shell replaces it. |
| Windows | Supported upstream. **Not verified yet** in this project (no Windows machine in the spike). |
| Android | Supported upstream (servoshell runs on Android 10+). Requires our own JNI layer. **Not verified yet.** |

## What was verified (actual output)

- `cargo test -p nexus-engine-servo --features servo`: **1 passed**.
  The test `renderiza_una_pagina_local_y_reporta_eventos`:
  1. Creates Servo with `SoftwareRenderingContext` (no window, no GPU).
  2. Loads a `data:` page with a red background through `WebEngine::create_view`.
  3. Spins the event loop until `EngineEvent::LoadFinished` arrives.
  4. Takes a screenshot and checks that the centre pixel is `rgb(255,0,0)`.
  5. Checks that `page_title()` is `"Nexus"`.
- Clean build time on 2 cores / 7 GB RAM: about 10 minutes, 583 crates (debug, no debuginfo).
- `mozjs_sys` (SpiderMonkey) **downloaded a prebuilt static library from GitHub Releases**
  instead of compiling it. Set `MOZJS_FROM_SOURCE=1` to force a source build
  (much slower, needs the full SpiderMonkey toolchain).
- `cargo clippy -p nexus-engine-servo --features servo --all-targets`: no warnings.

## Servo 0.9 embedding API (read from the 0.9.0 source)

Embedding takes five steps (from the crate docs in `lib.rs`):

1. **`EventLoopWaker`**: a trait with `wake()` and `clone_box()`. Servo calls `wake()`
   from other threads. The embedder must then call `Servo::spin_event_loop()` on the
   main thread (with winit: send a user event from `wake()`).
2. **`ServoBuilder`**: `ServoBuilder::default().event_loop_waker(..).preferences(..).build()`.
   **Only one `Servo` per process.** Options live in a singleton, and a second `build()` panics.
   `Servo` holds `Rc`s and is not `Send`, so it must stay on the main thread.
3. **`RenderingContext`**: three are provided.
   - `WindowRenderingContext`: desktop, built from a raw window/display handle (winit).
   - `OffscreenRenderingContext`: draws into a texture of a parent context. This is how
     several views (tabs, browser chrome) can be composited into one window.
   - `SoftwareRenderingContext`: CPU only. Used by our tests.
4. **`WebViewBuilder`**: `WebViewBuilder::new(&servo, rendering_context).url(..).delegate(..)
   .hidpi_scale_factor(..).build()`. Each `WebView` is one tab.
5. **Event processing**:
   - Servo → embedder through `WebViewDelegate`: `notify_url_changed`,
     `notify_page_title_changed`, `notify_load_status_changed`, `notify_new_frame_ready`
     (the embedder must call `webview.paint()` and then `rendering_context.present()`),
     `request_navigation`, `load_web_resource`, `show_embedder_control`
     (dialogs, `<select>`, context menus, file pickers, IME).
   - Embedder → Servo through `WebView`: `load`, `reload`, `go_back`, `go_forward`,
     `resize`, `set_hidpi_scale_factor`, `notify_input_event(InputEvent::{Keyboard, MouseButton,
     MouseMove, Wheel, Touch, Ime, ..})`, `notify_scroll_event`, `set_page_zoom`,
     `evaluate_javascript`, `take_screenshot`.
   - **Every call must be followed by `servo.spin_event_loop()`.**
6. **Resizing**: `RenderingContext::resize(size)` and then `WebView::resize(size)`.
   The official `winit_minimal.rs` example shows the pattern.

### Hooks that matter for the roadmap

| Need | Servo 0.9 hook |
|---|---|
| AdBlock (EasyList) | `WebViewDelegate::load_web_resource`: intercept a request and answer it with a cancel or a custom response. |
| Privacy (tracking redirects, HTTPS-only) | `WebViewDelegate::request_navigation`: allow or deny each navigation. |
| History, titles | `notify_url_changed`, `notify_page_title_changed`. |
| Downloads | Not exposed as a dedicated API in 0.9. **To be investigated** before the downloads phase. |
| Cookies / site data | `SiteDataManager`, `NetworkManager`. |
| Passwords (autofill) | No dedicated API. Possible through `UserContentManager` (user scripts) plus `evaluate_javascript`. |

## Integration paths evaluated

| Path | Status (Dec 2026) | Verdict |
|---|---|---|
| **Direct embedding** (`servo` crate) | Published on crates.io with a monthly release train. Official example: `winit_minimal.rs`. Desktop and Android supported upstream. | **Selected.** Verified working here. One dependency, full control over tabs, chrome and request interception. |
| **servoshell** | The official demo browser (egui chrome, desktop and Android ports). Lives in the Servo monorepo and is built with `mach`. | **Reference only.** We copy its patterns (input mapping, Android JNI layout) but do not fork it: forking ties us to the monorepo and `mach`. |
| **tauri-runtime-verso** | Experimental since March 2025. It needs a separate Verso executable, was never published on crates.io, and the Verso project has stalled. | **Rejected.** |
| **tauri-runtime-servo** (copse-dev, 0.1.0) | Third-party, experimental, "no stable API". Desktop only (no Android). **No support for several Servo webviews in one window.** Its patches are based on Servo 0.5. | **Rejected for now.** It cannot host our two-view layout (chrome plus content) and does not reach Android. Worth rechecking later. |

## Selected architecture

```
apps/desktop (Tauri, system WebView)   ← current prototype, kept until replaced
apps/desktop-servo (nexus-servo)        ← winit window + Servo, production target (working)
apps/android (planned)                  ← JNI + SurfaceView, same engine crate

         UI / tabs / storage / adblock
                     │  only nexus_engine types (ViewId, EngineEvent, WebEngine)
                     ▼
           nexus-engine  (engine-neutral contract, no Servo types)
                     ▲
           nexus-engine-servo  (the ONLY crate that imports `servo`, feature "servo")
```

Rules:

- No crate except `nexus-engine-servo` may depend on `servo`.
- The browser chrome (address bar, tabs) will itself be an HTML page rendered by **Servo**
  in its own `WebView`, composited with `OffscreenRenderingContext`. That way the
  "Premium Dark UI" is HTML/CSS that we can reuse from the Tauri prototype, and there
  is a single rendering engine.
- The `servo` feature is off by default so `cargo check --workspace` stays fast.
  CI must run the `--features servo` job separately.

### Engine contract additions (2026-12-19)

`nexus-engine` now also defines `Waker` (`Send + Sync`, required by Servo's
`EventLoopWaker`), `InputEvent` (mouse move/button, wheel, key with DOM names),
`Modifiers`, `MouseButton`, plus `handle_input`, `set_scale_factor` and `present`.
Wheel sign convention: positive `dy` scrolls up, the same as winit and Servo.
The shell has no `servo` dependency: only `nexus-engine` + `nexus-engine-servo`.

### Finding: inline SVG

Servo 0.9 did not draw inline `<svg>` icons in the chrome page (verified on Linux).
The chrome uses text glyphs and CSS shapes instead.

## Compatibility findings

1. **SQLite conflict (fixed).** `servo-net 0.9` uses `rusqlite 0.38`. Only one
   `libsqlite3-sys` can be linked, so `nexus-storage` moved from `rusqlite 0.31` to `0.38`.
   All 6 storage tests still pass.
2. **`adblock 0.8.12` was broken** on a fresh lockfile: `rmp-serde 0.15.5` calls functions
   that `rmp 0.8.15` removed. Pinned `rmp = 0.8.14` in `Cargo.lock`. A proper fix
   (upgrade `adblock`) belongs to the AdBlock phase.
3. **MSRV**: `servo 0.9.0` needs Rust ≥ 1.88. Spike toolchain: 1.97.0.
4. **One Servo per process**: tabs must be several `WebView`s on a single `Servo`,
   never several engines.
5. **Main-thread only**: `WebEngine` is deliberately not `Send`.
6. **Default features** of `servo` pull `aws-lc-rs` (TLS), `js_jit`, `multiprocess`,
   devtools and bundled fonts/resources. Trim them in a later step to reduce size.
7. Upstream gaps noted by third-party embedders: no `contenteditable`, no CSS `:has()`
   in stock Servo, and heavy JS sites are slower than Chromium. Expect site
   compatibility issues. They should be tracked, not hidden.

## Windows build requirements (upstream instructions, not yet verified here)

- Rust via `rustup` (MSVC toolchain, ≥ 1.88).
- Visual Studio 2022 Build Tools with:
  - Windows 10/11 SDK ≥ 10.0.19041.0
  - MSVC v143 C++ x64/x86 build tools
  - C++ ATL for v143
- `uv` (Python) and `winget` are needed by `mach bootstrap`. For the crates.io build, the
  open question is whether the prebuilt `mozjs` archive covers
  `x86_64-pc-windows-msvc`. If not, the source build needs the SpiderMonkey toolchain.
  **First Windows task: run `cargo test -p nexus-engine-servo --features servo` on Windows 11.**
- `WindowRenderingContext` needs an OpenGL/ANGLE path on Windows. Check GPU drivers
  and remote-desktop sessions.

## Android integration requirements (upstream instructions, not yet verified here)

- `ANDROID_SDK_ROOT`, `ANDROID_NDK_ROOT`, and the SDK packages `build-tools;36.0.0`,
  `platform-tools`, `platforms;android-37.2`, NDK `29.0.14206865`. The upstream
  README also mentions NDK `28.2.13676358` in one place, so confirm which one is
  current before pinning.
- Target `aarch64-linux-android` (plus `x86_64-linux-android` for the emulator).
- Pattern copied from servoshell's Android port: a Java/Kotlin `SurfaceView` (`ServoView`),
  a JNI bridge (`jni-rs`, `#[unsafe(no_mangle)]` functions), and Rust that creates
  the rendering context from the `ANativeWindow` and drives `nexus-engine-servo`.
- Servo itself must run on one dedicated thread that owns `Servo`. Android UI events are
  posted to it, and `EventLoopWaker` wakes it.
- Minimum Android version: servoshell runs on Android 10+.

## Technical limitations (honest list)

- Not verified on Windows or Android yet.
- Windowed rendering verified only on Linux/X11 with Mesa (software GL under Xvfb), not
  on a real GPU, Wayland or Windows.
- Mouse, wheel and keyboard are forwarded. Still missing: IME/composition, clipboard
  shortcuts, touch, dialogs (`alert`), `<select>` pop-ups, context menu, cursor shape.
- Key names come from winit's `Debug` names, which match the DOM names for common keys;
  rare keys may arrive as `Unidentified`.
- Servo only resolves a click after a frame has been painted following the load.
  Clicks sent earlier are lost (this matters for automated tests, not for users).
- Downloads and password autofill have no first-class API in Servo 0.9.
- Servo releases monthly, and the API can change between versions. We pin `=0.9.0`
  and upgrade on purpose.
- Debug binaries are large (hundreds of MB). Release and LTO settings come later.

## Implementation steps

1. ✅ Engine contract (`nexus-engine`): `ViewId`, `PixelSize`, `EngineEvent`, `WebEngine`.
2. ✅ `ServoEngine` (`nexus-engine-servo`, feature `servo`) plus a headless render test.
3. ✅ **`apps/desktop-servo`** (binary `nexus-servo`): winit 0.30 window, `WindowRenderingContext`,
   one `ServoEngine`, a waker that sends a winit user event, and `spin()` on that event.
   Forwards resize, HiDPI, mouse, wheel and keyboard. Verified 2026-12-19 under Xvfb + Mesa
   (screenshot: `docs/img/servo-shell-linux.png`). Input verified by `tests/headless.rs`
   (click into an `<input>`, typing, Backspace, wheel scroll).
4. ✅ (2026-12-19) Browser chrome as a second Servo `WebView` (reuse `apps/desktop/ui/index.html`),
   composited with `OffscreenRenderingContext`. Chrome ↔ Rust messages through a
   custom protocol or `evaluate_javascript`.
   Chrome ↔ Rust uses an intercepted internal host (`https://nexus.internal`) and
   `fetch("/ipc?m=...")`, not a custom protocol. Verified on Linux (screenshot:
   `docs/img/servo-browser-linux.png`).
5. ✅ History hooked to `UrlChanged` / `TitleChanged`.
6. ✅ Tabs (`nexus-tabs`) = several `ViewId`s on the same engine.
7. ✅ CI: Linux and Windows jobs (`.github/workflows/servo.yml`).
8. 🟡 Windows: with the `angle` feature (Servo `no-wgl`, ANGLE over Direct3D 11) it compiles,
   renders and passes every test in CI (Windows Server 2025, no GPU). WGL needs the driver
   extension `WGL_NV_DX_interop`. Not yet tried on a real Windows 11 PC (see `WINDOWS_VALIDATION.md`).
   Then Android JNI shell.
9. Only then: AdBlock (`load_web_resource`), privacy, downloads, vault.
10. Retire the Tauri prototype once the Servo shell has feature parity.
