//! Pola formularzy: rodzaj, wartość i zaznaczenie.
//!
//! Atrybuty `value`, `checked` i `selected` to tylko stan początkowy. Bieżący stan trzymamy osobno,
//! żeby czytały go z jednego miejsca kaskada, układ i wysyłanie formularza.

use crate::{Document, NodeId};
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    /// Pole tekstowe i jego odmiany, np. `email` lub `search`.
    Text,
    Password,
    TextArea,
    Check,
    Radio,
    Select,
    Submit,
    Reset,
    Button,
    /// Przycisk wysyłający w postaci obrazu.
    Image,
    File,
    Hidden,
    Range,
    Color,
}

/// Stan zmieniony przez użytkownika.
#[derive(Default, Clone)]
pub(crate) struct Live {
    value: Option<String>,
    checked: Option<bool>,
}

impl Document {
    pub fn control(&self, n: NodeId) -> Option<Control> {
        let html = self.ns(n)? == crate::Ns::Html;
        let kind = self.attr(n, "type").unwrap_or_default();
        let is = |k: &str| kind.trim().eq_ignore_ascii_case(k);
        Some(match self.tag(n).filter(|_| html)? {
            "textarea" => Control::TextArea,
            "select" => Control::Select,
            "button" if is("button") => Control::Button,
            "button" if is("reset") => Control::Reset,
            "button" => Control::Submit,
            "input" => {
                const KINDS: [(&str, Control); 11] = [
                    ("password", Control::Password), ("checkbox", Control::Check), ("radio", Control::Radio), ("submit", Control::Submit),
                    ("reset", Control::Reset), ("button", Control::Button), ("image", Control::Image), ("file", Control::File),
                    ("hidden", Control::Hidden), ("range", Control::Range), ("color", Control::Color),
                ];
                KINDS.iter().find(|k| is(k.0)).map_or(Control::Text, |k| k.1)
            }
            _ => return None,
        })
    }

    /// Czy w polu się pisze.
    pub fn is_editable(&self, n: NodeId) -> bool {
        matches!(self.control(n), Some(Control::Text | Control::Password | Control::TextArea))
    }

    /// Bieżąca wartość pola. Dla `<option>` to wartość, którą wysyła `<select>`.
    pub fn value(&self, n: NodeId) -> Cow<'_, str> {
        if let Some(v) = self.live.get(&n).and_then(|l| l.value.as_deref()) {
            return v.into();
        }
        if self.is_html(n, "textarea") {
            return self.text_content(n).into();
        }
        match self.attr(n, "value") {
            Some(v) => v.into(),
            None if self.is_html(n, "option") => self.label(n).into(),
            None if matches!(self.control(n), Some(Control::Check | Control::Radio)) => "on".into(),
            None => "".into(),
        }
    }

    pub fn set_value(&mut self, n: NodeId, value: String) {
        self.live.entry(n).or_default().value = Some(value);
    }

    /// Zaznaczenie pola wyboru, przycisku opcji albo pozycji listy.
    pub fn is_checked(&self, n: NodeId) -> bool {
        let live = self.live.get(&n).and_then(|l| l.checked);
        live.unwrap_or_else(|| self.attr(n, if self.is_html(n, "option") { "selected" } else { "checked" }).is_some())
    }

    pub fn set_checked(&mut self, n: NodeId, on: bool) {
        self.live.entry(n).or_default().checked = Some(on);
    }

    /// Cofa zmiany użytkownika w polu.
    pub fn reset_control(&mut self, n: NodeId) {
        self.live.remove(&n);
    }

    /// Tekst pozycji listy bez zbędnych odstępów.
    pub fn label(&self, option: NodeId) -> String {
        match self.attr(option, "label").filter(|l| !l.is_empty()) {
            Some(l) => l.to_owned(),
            None => self.text_content(option).split_ascii_whitespace().collect::<Vec<_>>().join(" "),
        }
    }

    pub fn options(&self, select: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.descendants(select).filter(|&o| self.is_html(o, "option"))
    }

    /// Wybrana pozycja listy jednokrotnego wyboru.
    pub fn selected(&self, select: NodeId) -> Option<NodeId> {
        let first = || self.options(select).find(|&o| !self.is_disabled(o));
        self.options(select).filter(|&o| self.is_checked(o)).last().or_else(first)
    }

    /// Czy lista pokazuje wszystkie pozycje naraz, zamiast rozwijać się po kliknięciu.
    pub fn is_listbox(&self, select: NodeId) -> bool {
        self.attr(select, "multiple").is_some() || self.attr(select, "size").and_then(|s| s.trim().parse::<u32>().ok()).is_some_and(|s| s > 1)
    }

    /// Wyłączone pole nie reaguje i nie jest wysyłane. Wyłączają je też `<fieldset>` i `<optgroup>`.
    pub fn is_disabled(&self, n: NodeId) -> bool {
        let off = |n: NodeId| self.attr(n, "disabled").is_some();
        if off(n) {
            return true;
        }
        if self.is_html(n, "option") {
            return self.parent(n).is_some_and(|p| self.is_html(p, "optgroup") && off(p));
        }
        let mut below = n;
        while let Some(p) = self.parent(below) {
            // Pola w pierwszej `<legend>` działają mimo wyłączonego zestawu.
            let legend = || self.children(p).find(|&c| self.is_html(c, "legend")) == Some(below);
            if self.is_html(p, "fieldset") && off(p) && !legend() {
                return true;
            }
            below = p;
        }
        false
    }

    /// Formularz, do którego należy pole.
    pub fn form_of(&self, n: NodeId) -> Option<NodeId> {
        if let Some(id) = self.attr(n, "form") {
            return self.descendants(NodeId::ROOT).find(|&f| self.attr(f, "id") == Some(id)).filter(|&f| self.is_html(f, "form"));
        }
        self.ancestors(n).find(|&p| self.is_html(p, "form"))
    }

    /// Pola formularza w kolejności dokumentu.
    pub fn controls(&self, form: Option<NodeId>) -> impl Iterator<Item = NodeId> + '_ {
        self.descendants(NodeId::ROOT).filter(move |&n| self.control(n).is_some() && self.form_of(n) == form)
    }

    /// Czy pole jest wymagane, a zostało puste.
    pub fn is_missing(&self, n: NodeId) -> bool {
        self.attr(n, "required").is_some()
            && !self.is_disabled(n)
            && match self.control(n) {
                Some(Control::Check) => !self.is_checked(n),
                Some(Control::Radio) => !self.radio_group(n).iter().any(|&r| self.is_checked(r)),
                Some(Control::Select) => self.selected(n).is_none_or(|o| self.value(o).is_empty()),
                Some(Control::Text | Control::Password | Control::TextArea) => self.attr(n, "readonly").is_none() && self.value(n).is_empty(),
                _ => false,
            }
    }

    /// Czy pole, formularz albo zestaw pól ma poprawną zawartość. `None`, gdy element się nie sprawdza.
    /// Wyrażenia z `pattern` i własne komunikaty strony zna tylko JavaScript, więc tu się nie liczą.
    pub fn is_valid(&self, n: NodeId) -> Option<bool> {
        if self.is_html(n, "form") {
            return Some(self.controls(Some(n)).all(|c| self.is_valid(c) != Some(false)));
        }
        if self.is_html(n, "fieldset") {
            return Some(self.descendants(n).all(|c| self.control(c).is_none() || self.is_valid(c) != Some(false)));
        }
        let kind = self.control(n)?;
        if self.is_disabled(n) || self.attr(n, "readonly").is_some() || matches!(kind, Control::Hidden | Control::Reset | Control::Button) {
            return None;
        }
        let v = self.value(n);
        let number = |s: &str| s.trim().parse::<f64>().ok();
        let limit = |a: &str| self.attr(n, a).and_then(number);
        let fits = v.is_empty()
            || kind != Control::Text
            || match self.attr(n, "type").unwrap_or_default().to_ascii_lowercase().as_str() {
                "email" => {
                    let one = |s: &str| s.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !s.contains(char::is_whitespace) && !b.contains('@') && !b.starts_with('.') && !b.ends_with('.') && !b.contains(".."));
                    if self.attr(n, "multiple").is_some() { v.split(',').all(|s| one(s.trim())) } else { one(&v) }
                }
                "url" => v.split_once(':').is_some_and(|(s, r)| !r.is_empty() && s.starts_with(|c: char| c.is_ascii_alphabetic())),
                "number" => number(&v).is_some_and(|v| limit("min").is_none_or(|m| v >= m) && limit("max").is_none_or(|m| v <= m)),
                _ => true,
            };
        Some(fits && !self.is_missing(n))
    }

    /// Przyciski opcji, z których wolno zaznaczyć tylko jeden, razem z `radio`.
    pub fn radio_group(&self, radio: NodeId) -> Vec<NodeId> {
        let Some(name) = self.attr(radio, "name").filter(|n| !n.is_empty()) else { return vec![radio] };
        self.controls(self.form_of(radio)).filter(|&n| self.control(n) == Some(Control::Radio) && self.attr(n, "name") == Some(name)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stan_jest_osobno_od_atrybutow() {
        let mut d = Document::new();
        let form = d.create_element("form");
        d.append(NodeId::ROOT, form);
        let mut add = |parent, tag, attrs: &[(&str, &str)]| {
            let n = d.create_element(tag);
            attrs.iter().for_each(|(k, v)| d.set_attr(n, k, v));
            d.append(parent, n);
            n
        };
        let text = add(form, "input", &[("value", "a")]);
        let set = add(form, "fieldset", &[("disabled", "")]);
        let r1 = add(set, "input", &[("type", "RADIO"), ("name", "r"), ("checked", "")]);
        let r2 = add(form, "input", &[("type", "radio"), ("name", "r")]);
        let list = add(form, "select", &[]);
        let (o1, o2) = (add(list, "option", &[("disabled", "")]), add(list, "option", &[("value", "2")]));

        d.set_value(text, "b".into());
        assert_eq!((&*d.value(text), d.attr(text, "value")), ("b", Some("a")));
        d.reset_control(text);
        assert_eq!(d.value(text), "a");
        assert_eq!(d.radio_group(r2), [r1, r2]);
        assert!(d.is_checked(r1) && d.is_disabled(r1) && !d.is_disabled(r2));
        assert_eq!((d.control(r1), &*d.value(r2)), (Some(Control::Radio), "on"));
        assert_eq!(d.selected(list), Some(o2));
        d.set_checked(o1, true);
        assert_eq!(d.selected(list), Some(o1));
        assert_eq!(d.controls(Some(form)).count(), 4);
    }
}
