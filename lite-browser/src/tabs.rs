//! Tabs. A sleeping tab has no `WebView`: dropping it releases the page.
use std::time::{Duration, Instant};
use servo::{WebView, WebViewId};

pub const SLEEP_AFTER: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Tab {
    pub view: Option<WebView>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub hidden_since: Option<Instant>,
}

#[derive(Default)]
pub struct Tabs {
    pub list: Vec<Tab>,
    pub active: usize,
    pub closed: Vec<String>,
}

impl Tabs {
    pub fn by_id(&mut self, id: WebViewId) -> Option<&mut Tab> {
        self.list.iter_mut().find(|t| t.view.as_ref().is_some_and(|v| v.id() == id))
    }

    /// Hands back the views of due background tabs so the caller drops them outside the borrow.
    pub fn sleep(&mut self, all: bool) -> Vec<WebView> {
        let active = self.active;
        self.list.iter_mut().enumerate()
            .filter(|(i, t)| *i != active && (all || t.hidden_since.is_some_and(|s| s.elapsed() >= SLEEP_AFTER)))
            .filter_map(|(_, t)| { t.loading = false; t.view.take() })
            .collect()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.list.iter().enumerate()
            .filter(|(i, t)| *i != self.active && t.view.is_some())
            .filter_map(|(_, t)| t.hidden_since.map(|s| s + SLEEP_AFTER))
            .min()
    }
}
