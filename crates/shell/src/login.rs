//! The question for a name and a password, when a server answers a page with `WWW-Authenticate: Basic`.
//!
//! It comes only after the server's own answer has replaced the page in the tab, so it never stands over a page of somebody else,
//! and nothing that a page only contains can ask it. The words are ours: what the server says about itself isn't shown.

use crate::{
    browser::{Browser, Focus},
    popup::Kind,
    ui,
};
use rf_net::{Response, Url};

/// What a tab's server wants to know.
pub struct Login {
    pub url: Url,
    /// It has just refused an answer.
    pub refused: bool,
    shown: bool,
}

impl Login {
    pub fn wanted(r: &Response, refused: bool) -> Option<Login> {
        r.wants_login().then(|| Login { url: r.url.clone(), refused, shown: false })
    }

    /// The reader went to another tab without an answer, so the question comes back together with this one.
    pub fn put_off(&mut self) {
        self.shown = false;
    }
}

impl Browser {
    /// Asks as soon as the page is in front of the reader and nothing else takes what they type.
    pub fn offer_login(&mut self) {
        let free = self.popup.is_none() && self.focus == Focus::Page && !self.in_script();
        let at = self.at;
        let t = &mut self.tabs[at];
        if let Some(l) = t.login.as_mut().filter(|l| free && !l.shown && t.pending.is_none()) {
            l.shown = true;
            let html = ui::login(&l.url.authority(), l.url.is_private(), l.refused);
            self.show_sheet(Kind::Login, html, "name");
        }
    }

    pub fn answer_login(&mut self, id: &str) {
        let Some(l) = self.list.as_ref().filter(|_| matches!(id, "ok" | "no")) else { return };
        let (name, password) = (l.page.text_in("name"), l.page.text_in("password"));
        let at = self.at;
        let login = self.tabs[at].login.take();
        self.close_list();
        if let Some(l) = login.filter(|_| id == "ok") {
            self.loader.client().sign_in(&l.url, &name, &password);
            self.reload_in(at, true);
            self.tabs[at].signing = true;
        }
    }
}
