//! Almacenamiento local en SQLite.
//!
//! `History` guarda cada página visitada con su título y su texto, y permite
//! buscar dentro de ese texto con FTS5 (índice de texto completo de SQLite).
//! La búsqueda ignora acentos: "cancion" encuentra "canción".

use rusqlite::{params, Connection};
use serde::Serialize;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Marcas que rodean las palabras encontradas dentro de `snippet`.
/// Son caracteres de control (no HTML) para que la interfaz los escape con seguridad.
pub const MARK_START: char = '\u{2}';
pub const MARK_END: char = '\u{3}';

/// Máximo de caracteres de texto que se guardan por página.
pub const MAX_CONTENT_CHARS: usize = 20_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Fragmento del texto de la página con las coincidencias marcadas.
    pub snippet: String,
    /// Segundos desde 1970 (UTC).
    pub last_visit: i64,
    pub visit_count: i64,
}

pub struct History {
    conn: Connection,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS pages (
    id          INTEGER PRIMARY KEY,
    url         TEXT    NOT NULL UNIQUE,
    title       TEXT    NOT NULL DEFAULT '',
    content     TEXT    NOT NULL DEFAULT '',
    last_visit  INTEGER NOT NULL,
    visit_count INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS pages_last_visit ON pages(last_visit DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS pages_fts USING fts5(
    url, title, content,
    content = 'pages', content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS pages_ai AFTER INSERT ON pages BEGIN
    INSERT INTO pages_fts(rowid, url, title, content)
    VALUES (new.id, new.url, new.title, new.content);
END;
CREATE TRIGGER IF NOT EXISTS pages_ad AFTER DELETE ON pages BEGIN
    INSERT INTO pages_fts(pages_fts, rowid, url, title, content)
    VALUES ('delete', old.id, old.url, old.title, old.content);
END;
CREATE TRIGGER IF NOT EXISTS pages_au AFTER UPDATE OF url, title, content ON pages BEGIN
    INSERT INTO pages_fts(pages_fts, rowid, url, title, content)
    VALUES ('delete', old.id, old.url, old.title, old.content);
    INSERT INTO pages_fts(rowid, url, title, content)
    VALUES (new.id, new.url, new.title, new.content);
END;
"#;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Convierte lo que escribe el usuario en una consulta FTS5 segura:
/// cada palabra entre comillas y como prefijo ("rus" encuentra "rust").
fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|t| t.replace('"', ""))
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

impl History {
    pub fn open(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // Lo borrado se sobrescribe con ceros en el archivo, no solo se marca libre.
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Registra una visita (suma 1 al contador si la URL ya existía).
    pub fn record_visit(&self, url: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO pages(url, last_visit) VALUES (?1, ?2)
             ON CONFLICT(url) DO UPDATE SET last_visit = excluded.last_visit,
                                            visit_count = visit_count + 1",
            params![url, now()],
        )?;
        Ok(())
    }

    /// Guarda el título y el texto de una página para poder buscar en ellos.
    pub fn update_content(&self, url: &str, title: &str, content: &str) -> rusqlite::Result<()> {
        let content: String = content.chars().take(MAX_CONTENT_CHARS).collect();
        self.conn.execute(
            "INSERT INTO pages(url, title, content, last_visit) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title, content = excluded.content",
            params![url, title.trim(), content, now()],
        )?;
        Ok(())
    }

    /// Actualiza solo el título (crea la entrada si no existía).
    pub fn update_title(&self, url: &str, title: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO pages(url, title, last_visit) VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![url, title.trim(), now()],
        )?;
        Ok(())
    }

    /// Busca en URL, título y texto. Con la consulta vacía devuelve lo más reciente.
    pub fn search(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<HistoryEntry>> {
        let Some(q) = fts_query(query) else {
            return self.recent(limit);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.url, p.title,
                    snippet(pages_fts, 2, ?2, ?3, '…', 16),
                    p.last_visit, p.visit_count
             FROM pages_fts
             JOIN pages p ON p.id = pages_fts.rowid
             WHERE pages_fts MATCH ?1
             ORDER BY bm25(pages_fts, 2.0, 6.0, 1.0), p.visit_count DESC, p.last_visit DESC
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            params![
                q,
                MARK_START.to_string(),
                MARK_END.to_string(),
                limit as i64
            ],
            Self::row,
        )?;
        rows.collect()
    }

    pub fn recent(&self, limit: usize) -> rusqlite::Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, '', last_visit, visit_count
             FROM pages ORDER BY last_visit DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], Self::row)?;
        rows.collect()
    }

    /// Borra todo el historial: filas, índice de búsqueda y lo que quede en el
    /// diario WAL (si no, el texto borrado seguiría en `history.db-wal`).
    pub fn clear(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "DELETE FROM pages;
             INSERT INTO pages_fts(pages_fts) VALUES ('rebuild');
             VACUUM;",
        )?;
        self.checkpoint()
    }

    /// Borra una página del historial. Devuelve `true` si existía.
    pub fn delete_url(&self, url: &str) -> rusqlite::Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM pages WHERE url = ?1", params![url])?;
        self.checkpoint()?;
        Ok(n > 0)
    }

    /// Vuelca el diario WAL a la base y lo vacía (sin efecto en memoria).
    fn checkpoint(&self) -> rusqlite::Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(()),
                e => Err(e),
            })
    }

    fn row(r: &rusqlite::Row) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            url: r.get(0)?,
            title: r.get(1)?,
            snippet: r.get(2)?,
            last_visit: r.get(3)?,
            visit_count: r.get(4)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> History {
        let h = History::open_in_memory().unwrap();
        h.record_visit("https://www.rust-lang.org/").unwrap();
        h.update_content(
            "https://www.rust-lang.org/",
            "Rust Programming Language",
            "A language empowering everyone to build reliable and efficient software.",
        )
        .unwrap();
        h.record_visit("https://es.wikipedia.org/wiki/Puerto_Rico")
            .unwrap();
        h.update_content(
            "https://es.wikipedia.org/wiki/Puerto_Rico",
            "Puerto Rico - Wikipedia",
            "La canción típica de la isla incluye la plena y la bomba.",
        )
        .unwrap();
        h
    }

    #[test]
    fn busca_en_el_texto_de_la_pagina() {
        let r = sample().search("reliable software", 10).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].url, "https://www.rust-lang.org/");
        assert!(r[0].snippet.contains(MARK_START));
    }

    #[test]
    fn ignora_acentos_y_acepta_prefijos() {
        let r = sample().search("cancion ple", 10).unwrap();
        assert_eq!(r[0].title, "Puerto Rico - Wikipedia");
    }

    #[test]
    fn busca_en_url_y_titulo() {
        assert_eq!(sample().search("wikipedia", 10).unwrap().len(), 1);
        assert_eq!(sample().search("rust-lang", 10).unwrap().len(), 1);
    }

    #[test]
    fn consulta_vacia_devuelve_recientes_y_cuenta_visitas() {
        let h = sample();
        h.record_visit("https://www.rust-lang.org/").unwrap();
        let r = h.search("   ", 10).unwrap();
        assert_eq!(r.len(), 2);
        let rust = r.iter().find(|e| e.url.contains("rust")).unwrap();
        assert_eq!(rust.visit_count, 2);
        // Visitar otra vez no borra el texto indexado.
        assert_eq!(h.search("efficient", 10).unwrap().len(), 1);
    }

    #[test]
    fn comillas_no_rompen_la_consulta() {
        assert!(sample().search("\"rust\" OR", 10).is_ok());
    }

    #[test]
    fn actualizar_titulo_no_borra_el_texto() {
        let h = sample();
        h.update_title("https://www.rust-lang.org/", "Rust nuevo")
            .unwrap();
        let r = h.search("efficient", 10).unwrap();
        assert_eq!(r[0].title, "Rust nuevo");
        h.update_title("https://nuevo.example/", "Nueva").unwrap();
        assert_eq!(h.search("nueva", 10).unwrap().len(), 1);
    }

    #[test]
    fn limpiar_borra_todo() {
        let h = sample();
        h.clear().unwrap();
        assert!(h.search("", 10).unwrap().is_empty());
        assert!(h.search("rust", 10).unwrap().is_empty());
    }

    #[test]
    fn borrar_no_deja_rastro_en_el_archivo() {
        let dir = std::env::temp_dir().join(format!("nexus-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.db");
        let secret = "TextoSecretoNexus4242";
        {
            let h = History::open(&path).unwrap();
            h.record_visit("https://a.example/").unwrap();
            h.update_title("https://a.example/", secret).unwrap();
            h.record_visit("https://b.example/").unwrap();
            assert!(h.delete_url("https://a.example/").unwrap());
            assert!(!h.delete_url("https://a.example/").unwrap());
            // Borrar una sola página ya no deja su título en los archivos.
            assert!(!file_contains(&dir, secret), "queda tras delete_url");
            assert!(h.search(secret, 10).unwrap().is_empty());
            assert_eq!(h.recent(10).unwrap().len(), 1);
            h.clear().unwrap();
            assert!(h.recent(10).unwrap().is_empty());
        }
        assert!(!file_contains(&dir, secret), "queda tras clear");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ¿Algún archivo de la carpeta (base, -wal, -shm) contiene `text`?
    fn file_contains(dir: &std::path::Path, text: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap_or_default();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }
}
