# Arquitectura

```
apps/desktop          Prototipo Tauri (WebView del sistema). Se mantiene hasta tener el reemplazo.
apps/desktop-servo    Ventana winit + Servo (binario `nexus-servo`). Destino de producción. Funciona, sin barra aún.
apps/android          (planeado) JNI + SurfaceView sobre el mismo motor.

crates/
  nexus-core          Tipos y errores compartidos.
  nexus-engine        Contrato neutral del motor: ViewId, PixelSize, EngineEvent, InputEvent,
                      Waker, WebEngine. Sin tipos de Servo.
  nexus-engine-servo  ÚNICO crate que importa `servo` (feature "servo", apagada por defecto).
  nexus-storage       SQLite: historial con búsqueda FTS5.
  nexus-tabs, nexus-privacy, nexus-adblock, nexus-downloads, nexus-vault, nexus-ui
                      Esqueletos. Se implementan después de validar el renderizado.
```

Reglas:

1. Ningún crate fuera de `nexus-engine-servo` depende de `servo`. La UI habla solo con `nexus_engine`.
2. Un solo `Servo` por proceso, en el hilo principal. Cada pestaña es una `WebView`.
3. La interfaz del navegador será HTML/CSS renderizado por Servo, no un segundo motor.
4. AdBlock y privacidad se conectan a `load_web_resource` y `request_navigation` del delegado de Servo.

Detalles y fuentes: `docs/SERVO_INTEGRATION_RESEARCH.md`.
