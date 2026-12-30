#!/usr/bin/env bash
# Mide arranque, carga y memoria de Nexus con Servo (Linux).
#
#   scripts/bench.sh [debug|release] [corridas]
#
# Usa páginas locales (sin red, para que sea reproducible): una pequeña y una
# grande generada (2000 párrafos y una tabla de 500 filas). Sin pantalla usa
# xvfb-run. Imprime cada corrida y la mediana.
set -euo pipefail
profile="${1:-release}"
runs="${2:-5}"
root="$(cd "$(dirname "$0")/.." && pwd)"
bin="$root/target/$profile/nexus-servo"
[ -x "$bin" ] || { echo "falta $bin: cargo build $( [ "$profile" = release ] && echo --release ) -p nexus-desktop-servo --features servo"; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
small="$root/tests/pages/a.html"
big="$work/grande.html"
{
  echo '<!DOCTYPE html><html lang="es"><head><meta charset="utf-8"><title>Grande</title>'
  echo '<style>body{font:16px sans-serif;margin:24px} p{margin:6px 0} td{border:1px solid #ccc;padding:2px 6px}</style></head><body>'
  for i in $(seq 1 2000); do echo "<p>Párrafo $i: el veloz murciélago hindú comía feliz cardillo y kiwi.</p>"; done
  echo '<table>'; for i in $(seq 1 500); do echo "<tr><td>$i</td><td>fila $i</td><td>$((i*i))</td></tr>"; done; echo '</table>'
  echo '</body></html>'
} > "$big"

run() {
  local label="$1"; shift
  local out=()
  for i in $(seq 1 "$runs"); do
    line=$( (command -v xvfb-run >/dev/null && [ -z "${DISPLAY:-}" ] && xvfb-run -a "$bin" --no-history --bench "$@" || "$bin" --no-history --bench "$@") 2>/dev/null | grep '^\[bench\]' || echo "[bench] fallo")
    echo "  $label #$i $line"
    out+=("$line")
  done
  printf '%s\n' "${out[@]}" | python3 -c '
import sys, statistics as st
rows=[dict(kv.split("=") for kv in l.split()[1:]) for l in sys.stdin if "=" in l]
if not rows: print("  (sin datos)"); sys.exit()
for k in ("interfaz_ms","carga_total_ms","rss_mb","pico_mb"):
    vals=[float(r[k]) for r in rows if r.get(k,"n/d")!="n/d"]
    if vals: print(f"  mediana {k}: {st.median(vals):.0f}")'
}

echo "== $profile: página pequeña (1 pestaña)"; run pequena "file://$small"
echo "== $profile: página grande (1 pestaña)"; run grande "file://$big"
echo "== $profile: 5 pestañas"; run cinco "file://$small" "file://$big" "file://$small" "file://$big" "file://$small"
