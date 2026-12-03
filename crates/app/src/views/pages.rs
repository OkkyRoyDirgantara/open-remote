//! The vault pages other than hosts.

use gpui_kit::*;

use crate::views::forwards::ForwardsView;
use crate::views::keychain::KeychainView;
use crate::views::lists::{HistoryView, KnownHostsView, ProxiesView};
use crate::views::settings::SettingsView;
use crate::views::snippets::SnippetsView;
use crate::views::workspace::Page;

pub struct PageViews {
    pub keychain: Entity<KeychainView>,
    pub snippets: Entity<SnippetsView>,
    pub forwards: Entity<ForwardsView>,
    proxies: Entity<ProxiesView>,
    known: Entity<KnownHostsView>,
    pub history: Entity<HistoryView>,
    settings: Entity<SettingsView>,
}

impl PageViews {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        PageViews {
            keychain: cx.new(|cx| KeychainView::new(window, cx)),
            snippets: cx.new(|cx| SnippetsView::new(window, cx)),
            forwards: cx.new(|cx| ForwardsView::new(window, cx)),
            proxies: cx.new(|cx| ProxiesView::new(window, cx)),
            known: cx.new(|cx| KnownHostsView::new(window, cx)),
            history: cx.new(|cx| HistoryView::new(window, cx)),
            settings: cx.new(|cx| SettingsView::new(window, cx)),
        }
    }

    pub fn render(&self, p: Page) -> AnyElement {
        match p {
            Page::Keychain => self.keychain.clone().into_any_element(),
            Page::Snippets => self.snippets.clone().into_any_element(),
            Page::Forwards => self.forwards.clone().into_any_element(),
            Page::Proxies => self.proxies.clone().into_any_element(),
            Page::KnownHosts => self.known.clone().into_any_element(),
            Page::History => self.history.clone().into_any_element(),
            Page::Settings | Page::Hosts => self.settings.clone().into_any_element(),
        }
    }

    /// Stops running tunnels (locking the vault).
    pub fn stop_all(&self, cx: &mut App) {
        self.forwards.update(cx, |f, _| f.stop_all());
    }
}
