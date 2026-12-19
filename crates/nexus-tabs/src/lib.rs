//! Estado de las pestañas, independiente del motor.
//!
//! Cada pestaña está ligada a una vista del motor (`ViewId`) y guarda su propio
//! estado de navegación. Este crate no crea ni cierra vistas: solo lleva la cuenta.

use nexus_core::TabId;
use nexus_engine::ViewId;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tab {
    pub id: TabId,
    #[serde(skip)]
    pub view: ViewId,
    pub url: String,
    pub title: String,
    pub loading: bool,
}

impl Tab {
    /// Seguridad de la conexión según el esquema de la URL.
    pub fn security(&self) -> Security {
        match self.url.split(':').next().unwrap_or("") {
            "https" => Security::Secure,
            "http" => Security::Insecure,
            _ => Security::Local,
        }
    }

    /// Título para mostrar: el de la página o, si no tiene, la URL.
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.url
        } else {
            &self.title
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    Secure,
    Insecure,
    Local,
}

#[derive(Debug, Default)]
pub struct TabStrip {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
}

impl TabStrip {
    pub fn new() -> Self {
        Self::default()
    }

    /// Agrega una pestaña al final y la activa.
    pub fn add(&mut self, view: ViewId, url: &str) -> TabId {
        self.next_id += 1;
        let id = TabId(self.next_id);
        self.tabs.push(Tab {
            id,
            view,
            url: url.to_string(),
            title: String::new(),
            loading: true,
        });
        self.active = self.tabs.len() - 1;
        id
    }

    /// Quita la pestaña y devuelve su vista para que el llamador la cierre.
    /// Si era la activa, se activa la de la derecha (o la última).
    pub fn close(&mut self, id: TabId) -> Option<ViewId> {
        let index = self.index(id)?;
        let tab = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
        } else if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        Some(tab.view)
    }

    /// Activa una pestaña. Devuelve `false` si no existe.
    pub fn activate(&mut self, id: TabId) -> bool {
        match self.index(id) {
            Some(i) => {
                self.active = i;
                true
            }
            None => false,
        }
    }

    /// Activa la siguiente (o anterior con `backwards`), dando la vuelta.
    pub fn cycle(&mut self, backwards: bool) {
        let n = self.tabs.len();
        if n > 1 {
            self.active = if backwards {
                (self.active + n - 1) % n
            } else {
                (self.active + 1) % n
            };
        }
    }

    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn by_view_mut(&mut self, view: ViewId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.view == view)
    }

    fn index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: u64) -> (TabStrip, Vec<TabId>) {
        let mut s = TabStrip::new();
        let ids = (1..=n)
            .map(|i| s.add(ViewId(i), &format!("https://e{i}.com/")))
            .collect();
        (s, ids)
    }

    #[test]
    fn crear_activa_la_nueva() {
        let (s, ids) = strip(3);
        assert_eq!(s.len(), 3);
        assert_eq!(s.active().unwrap().id, ids[2]);
    }

    #[test]
    fn cambiar_de_pestana() {
        let (mut s, ids) = strip(3);
        assert!(s.activate(ids[0]));
        assert_eq!(s.active().unwrap().view, ViewId(1));
        assert!(!s.activate(TabId(99)));
        assert_eq!(s.active().unwrap().id, ids[0]);
        s.cycle(true);
        assert_eq!(s.active().unwrap().id, ids[2]);
        s.cycle(false);
        assert_eq!(s.active().unwrap().id, ids[0]);
    }

    #[test]
    fn cerrar_la_activa_pasa_a_la_derecha_o_a_la_ultima() {
        let (mut s, ids) = strip(3);
        s.activate(ids[1]);
        assert_eq!(s.close(ids[1]), Some(ViewId(2)));
        assert_eq!(s.active().unwrap().id, ids[2]);
        assert_eq!(s.close(ids[2]), Some(ViewId(3)));
        assert_eq!(s.active().unwrap().id, ids[0]);
        assert_eq!(s.close(ids[0]), Some(ViewId(1)));
        assert!(s.active().is_none());
        assert_eq!(s.close(ids[0]), None);
    }

    #[test]
    fn cerrar_una_a_la_izquierda_mantiene_la_activa() {
        let (mut s, ids) = strip(3);
        s.activate(ids[2]);
        s.close(ids[0]);
        assert_eq!(s.active().unwrap().id, ids[2]);
    }

    #[test]
    fn cada_pestana_tiene_su_estado() {
        let (mut s, _) = strip(2);
        let t = s.by_view_mut(ViewId(1)).unwrap();
        t.url = "http://a.com/".into();
        t.title = "A".into();
        t.loading = false;
        let b = s.by_view_mut(ViewId(2)).unwrap();
        assert_eq!(b.url, "https://e2.com/");
        assert!(b.loading);
        assert_eq!(s.tabs()[0].security(), Security::Insecure);
        assert_eq!(s.tabs()[1].security(), Security::Secure);
        assert_eq!(s.tabs()[1].display_title(), "https://e2.com/");
    }
}
