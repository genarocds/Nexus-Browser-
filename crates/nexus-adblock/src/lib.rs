//! Bloqueo con filtros EasyList (crate `adblock` de Brave).
use adblock::{
    lists::{FilterSet, ParseOptions},
    request::Request,
    Engine,
};
pub struct AdBlocker {
    engine: Engine,
}
impl AdBlocker {
    pub fn from_rules(rules: &[String]) -> Self {
        let mut set = FilterSet::new(false);
        set.add_filters(rules, ParseOptions::default());
        Self {
            engine: Engine::from_filter_set(set, true),
        }
    }
    pub fn should_block(&self, url: &str, source: &str, kind: &str) -> bool {
        Request::new(url, source, kind)
            .map(|r| self.engine.check_network_request(&r).matched)
            .unwrap_or(false)
    }
}
