//! Linie w odstępach między kolumnami, wierszami i elementami (CSS Gaps 1).

use crate::{
    color::{self, Paint},
    style::{BorderStyle, List, Rare, line, line_width},
    values::{Cur, Len},
};
use std::rc::Rc;

/// Kolejne wartości z listy: jedna albo `repeat()`.
#[derive(Clone, PartialEq, Debug)]
pub struct Run<T> {
    /// Liczba powtórzeń, przy `repeat(auto)` zero, a bez `repeat()` brak.
    pub times: Option<u32>,
    pub values: Rc<[T]>,
}

/// Gdzie linia się przerywa.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cut {
    Normal,
    None,
    Intersection,
}

/// Przy jakich polach linia jest widoczna.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Beside {
    Normal,
    All,
    Around,
    Between,
}

/// O ile skrócić koniec linii. `None` to `overlap-join`.
pub type Inset = Option<Len>;

/// Linie jednego kierunku.
#[derive(Clone)]
pub struct Lines<'a> {
    width: &'a List<Run<f32>>,
    style: &'a List<Run<BorderStyle>>,
    color: &'a List<Run<Paint>>,
    pub cut: Cut,
    pub beside: Beside,
    /// Na wolnym końcu i na skrzyżowaniu: początek i koniec.
    pub insets: [[&'a Inset; 2]; 2],
}

impl Cut {
    pub(crate) const TABLE: &'static [(&'static str, Cut)] = &[("normal", Cut::Normal), ("none", Cut::None), ("intersection", Cut::Intersection)];
}

impl Beside {
    pub(crate) const TABLE: &'static [(&'static str, Beside)] = &[("normal", Beside::Normal), ("all", Beside::All), ("around", Beside::Around), ("between", Beside::Between)];
}

/// Wartość dla `i`-tego z `count` odstępów.
fn nth<T: Copy>(list: &List<Run<T>>, initial: T, i: usize, count: usize) -> T {
    let Some(runs) = list.as_deref() else { return initial };
    let size = |r: &Run<T>| r.values.len() * r.times.unwrap_or(1) as usize;
    let walk = |runs: &[Run<T>], mut i: usize| {
        for r in runs {
            if i < size(r) {
                return r.values[i % r.values.len()];
            }
            i -= size(r);
        }
        initial
    };
    let total = |runs: &[Run<T>]| runs.iter().map(size).sum::<usize>();
    let Some(auto) = runs.iter().position(|r| r.times == Some(0)) else { return walk(runs, i % total(runs)) };
    let (lead, trail) = (total(&runs[..auto]), total(&runs[auto + 1..]));
    let tail = lead.max(count.saturating_sub(trail));
    match i {
        _ if i < lead => walk(&runs[..auto], i),
        _ if i >= tail => walk(&runs[auto + 1..], i - tail),
        _ => runs[auto].values[(i - lead) % runs[auto].values.len()],
    }
}

impl Lines<'_> {
    /// Czy cokolwiek może być widać.
    pub fn any(&self) -> bool {
        self.style.is_some()
    }

    /// Szerokość, styl i kolor linii w `i`-tym z `count` odstępów.
    pub fn nth(&self, i: usize, count: usize) -> (f32, BorderStyle, Paint) {
        (nth(self.width, 3.0, i, count), nth(self.style, BorderStyle::None, i, count), nth(self.color, Paint::Current, i, count))
    }
}

/// Lista, w której najwyżej jedno `repeat()` jest automatyczne. `f` czyta jedną wartość.
fn runs<T>(c: &mut Cur, f: &dyn Fn(&mut Cur) -> Option<T>) -> Option<Vec<Run<T>>> {
    let one = |c: &mut Cur| f(c).filter(|_| c.done());
    let mut out = Vec::new();
    for mut c in c.split_commas() {
        let repeat = c.attempt(|c| c.function().filter(|f| f.0.eq_ignore_ascii_case("repeat")));
        out.push(match repeat {
            None => Run { times: None, values: [one(&mut c)?].into() },
            Some((_, mut inner)) => {
                let times = if inner.keyword("auto") { 0 } else { u32::try_from(inner.integer().filter(|n| *n > 0)?).ok()? };
                if !inner.comma() || !c.done() {
                    return None;
                }
                Run { times: Some(times), values: inner.split_commas().iter_mut().map(one).collect::<Option<_>>()? }
            }
        });
    }
    (out.iter().filter(|r| r.times == Some(0)).count() < 2).then_some(out)
}

fn list<T: PartialEq>(v: Vec<Run<T>>, initial: T) -> List<Run<T>> {
    let plain = v.len() == 1 && v[0].times.is_none() && v[0].values[0] == initial;
    (!plain).then(|| v.into())
}

fn inset(c: &mut Cur) -> Option<Inset> {
    if c.keyword("overlap-join") { Some(None) } else { c.len().map(Some) }
}

fn insets(c: &mut Cur) -> Option<[Inset; 2]> {
    let a = inset(c)?;
    let b = c.attempt(inset).unwrap_or_else(|| a.clone());
    Some([a, b])
}

/// Nazwa bez kierunku i to, których linii dotyczy: między kolumnami i między wierszami.
fn split(name: &str) -> Option<(&str, [bool; 2])> {
    let (name, axes) = match (name.strip_prefix("column-"), name.strip_prefix("row-")) {
        (Some(n), _) => (n, [true, false]),
        (_, Some(n)) => (n, [false, true]),
        _ => (name, [true, true]),
    };
    let rest = name.strip_prefix("rule")?;
    Some((rest.strip_prefix('-').unwrap_or(rest), axes)).filter(|r| r.0.is_empty() || rest.starts_with('-'))
}

/// Części `rule-inset` o danej nazwie: na wolnym końcu i na skrzyżowaniu, początek i koniec.
fn corners(rest: &str) -> Option<[[bool; 2]; 2]> {
    let rest = rest.strip_prefix("inset")?;
    let (side, end) = match (rest.strip_prefix("-cap"), rest.strip_prefix("-junction")) {
        (Some(r), _) => ([true, false], r),
        (_, Some(r)) => ([false, true], r),
        _ => ([true, true], rest),
    };
    let ends = match end {
        "" => [true, true],
        "-start" => [true, false],
        "-end" => [false, true],
        _ => return None,
    };
    Some(side.map(|s| ends.map(|e| s && e)))
}

/// Czy właściwość dotyczy jednego końca linii, więc ma jedną wartość.
fn one_ended(rest: &str) -> bool {
    rest.ends_with("-start") || rest.ends_with("-end")
}

/// Ustawia właściwość albo skrót. `None` oznacza złą wartość albo obcą nazwę.
pub(crate) fn set(shared: &mut Rc<Rare>, name: &str, c: &mut Cur) -> Option<()> {
    if name == "rule-overlap" {
        let v = c.one_of(&[("row-over-column", false), ("column-over-row", true)]).filter(|_| c.done())?;
        Rc::make_mut(shared).rule_overlap = v;
        return Some(());
    }
    let (rest, axes) = split(name)?;
    macro_rules! put {
        ($v:expr => $($column:ident $row:ident),*) => {{
            let v = $v;
            if !c.done() { return None; }
            let r = Rc::make_mut(shared);
            if axes[0] { ($(r.$column),*) = v.clone(); }
            if axes[1] { ($(r.$row),*) = v; }
        }};
    }
    match rest {
        "width" => put!(list(runs(c, &line_width)?, 3.0) => column_rule_width row_rule_width),
        "style" => put!(list(runs(c, &|c| c.one_of(BorderStyle::TABLE))?, BorderStyle::None) => column_rule_style row_rule_style),
        "color" => put!(list(runs(c, &color::parse)?, Paint::Current) => column_rule_color row_rule_color),
        "break" => put!(c.one_of(Cut::TABLE)? => column_rule_break row_rule_break),
        "visibility-items" => put!(c.one_of(Beside::TABLE)? => column_rule_beside row_rule_beside),
        "" => {
            fn part<T: Clone>(v: &[Run<(f32, BorderStyle, Paint)>], f: fn(&(f32, BorderStyle, Paint)) -> T) -> Vec<Run<T>> {
                v.iter().map(|r| Run { times: r.times, values: r.values.iter().map(f).collect() }).collect()
            }
            let v = runs(c, &|c| if c.done() { None } else { line(c) })?;
            let v = (list(part(&v, |v| v.0), 3.0), list(part(&v, |v| v.1), BorderStyle::None), list(part(&v, |v| v.2), Paint::Current));
            put!(v => column_rule_width row_rule_width, column_rule_style row_rule_style, column_rule_color row_rule_color)
        }
        _ => {
            let at = corners(rest)?;
            let cap = if one_ended(rest) { inset(c).map(|v| [v.clone(), v]) } else { insets(c) }?;
            let junction = if rest == "inset" && c.delim('/') { insets(c)? } else { cap.clone() };
            if !c.done() {
                return None;
            }
            let r = Rc::make_mut(shared);
            for (row, _) in axes.iter().enumerate().filter(|a| *a.1) {
                for (i, v) in [&cap, &junction].into_iter().enumerate() {
                    for k in (0..2).filter(|&k| at[i][k]) {
                        *r.rule_inset_mut(row == 1)[i * 2 + k] = v[k].clone();
                    }
                }
            }
        }
    }
    Some(())
}

macro_rules! rule_fields {
    ($($f:ident)*) => {
        impl Rare {
            /// Czy linie w odstępach zostają takie same.
            pub(crate) fn same_rules(&self, o: &Rare) -> bool {
                true $(&& self.$f == o.$f)*
            }

            pub fn copy_rules(&mut self, from: &Rare) {
                $(self.$f.clone_from(&from.$f);)*
            }
        }
    };
}

rule_fields!(column_rule_width column_rule_style column_rule_color column_rule_break column_rule_beside
    column_rule_cap_start column_rule_cap_end column_rule_junction_start column_rule_junction_end
    row_rule_width row_rule_style row_rule_color row_rule_break row_rule_beside
    row_rule_cap_start row_rule_cap_end row_rule_junction_start row_rule_junction_end rule_overlap);

impl Rare {
    /// Czy w którymś kierunku są linie.
    pub fn ruled(&self) -> bool {
        self.column_rule_style.is_some() || self.row_rule_style.is_some()
    }

    /// Linie między wierszami albo między kolumnami.
    pub fn rule_lines(&self, row: bool) -> Lines<'_> {
        if row {
            Lines {
                width: &self.row_rule_width, style: &self.row_rule_style, color: &self.row_rule_color, cut: self.row_rule_break, beside: self.row_rule_beside,
                insets: [[&self.row_rule_cap_start, &self.row_rule_cap_end], [&self.row_rule_junction_start, &self.row_rule_junction_end]],
            }
        } else {
            Lines {
                width: &self.column_rule_width, style: &self.column_rule_style, color: &self.column_rule_color, cut: self.column_rule_break, beside: self.column_rule_beside,
                insets: [[&self.column_rule_cap_start, &self.column_rule_cap_end], [&self.column_rule_junction_start, &self.column_rule_junction_end]],
            }
        }
    }

    fn rule_inset_mut(&mut self, row: bool) -> [&mut Inset; 4] {
        if row {
            [&mut self.row_rule_cap_start, &mut self.row_rule_cap_end, &mut self.row_rule_junction_start, &mut self.row_rule_junction_end]
        } else {
            [&mut self.column_rule_cap_start, &mut self.column_rule_cap_end, &mut self.column_rule_junction_start, &mut self.column_rule_junction_end]
        }
    }
}

/// Zapis wartości, w którym kolory i długości podają `color` i `len`. Skrót nie do zapisania daje pusty tekst.
pub(crate) fn css(r: &Rare, name: &str, color: &dyn Fn(Paint) -> String, len: &dyn Fn(&Len) -> String) -> Option<String> {
    if name == "rule-overlap" {
        return Some(if r.rule_overlap { "column-over-row" } else { "row-over-column" }.into());
    }
    let (rest, axes) = split(name)?;
    if axes == [true, true] {
        let [a, b] = ["column-", "row-"].map(|p| css(r, &format!("{p}{name}"), color, len));
        return Some(a.filter(|a| b.as_ref() == Some(a)).unwrap_or_default());
    }
    let lines = r.rule_lines(axes[1]);
    fn whole<T>(l: &List<Run<T>>, initial: &str, f: &dyn Fn(&T) -> String) -> Vec<(Option<u32>, Vec<String>)> {
        l.as_deref().map_or_else(|| vec![(None, vec![initial.into()])], |l| l.iter().map(|r| (r.times, r.values.iter().map(f).collect())).collect())
    }
    let text = |v: Vec<(Option<u32>, Vec<String>)>| {
        let one = |(times, v): &(Option<u32>, Vec<String>)| match times {
            None => v[0].clone(),
            Some(0) => format!("repeat(auto, {})", v.join(", ")),
            Some(n) => format!("repeat({n}, {})", v.join(", ")),
        };
        v.iter().map(one).collect::<Vec<_>>().join(", ")
    };
    let word = |s: &BorderStyle| BorderStyle::TABLE.iter().find(|t| t.1 == *s).map_or("", |t| t.0).to_owned();
    let width = || whole(lines.width, "3px", &|w| crate::px(*w));
    let style = || whole(lines.style, "none", &word);
    let paint = || whole(lines.color, &color(Paint::Current), &|p| color(*p));
    let find = |table: &[(&'static str, Cut)]| table.iter().find(|t| t.1 == lines.cut).map(|t| t.0.to_owned());
    Some(match rest {
        "width" => text(width()),
        "style" => text(style()),
        "color" => text(paint()),
        "break" => find(Cut::TABLE)?,
        "visibility-items" => Beside::TABLE.iter().find(|t| t.1 == lines.beside)?.0.into(),
        "" => {
            let (w, s, c) = (width(), style(), paint());
            let shape = |v: &[(Option<u32>, Vec<String>)]| v.iter().map(|r| (r.0, r.1.len())).collect::<Vec<_>>();
            if shape(&w) != shape(&s) || shape(&s) != shape(&c) {
                return Some(String::new());
            }
            let join = |((w, s), c): ((&String, &String), &String)| format!("{w} {s} {c}");
            text(w.iter().zip(&s).zip(&c).map(|((w, s), c)| (w.0, w.1.iter().zip(&s.1).zip(&c.1).map(join).collect())).collect())
        }
        _ => {
            let at = corners(rest)?;
            let show = |i: &Inset| i.as_ref().map_or("overlap-join".into(), len);
            let v = lines.insets.map(|p| p.map(show));
            let used: Vec<&String> = at.iter().flatten().zip(v.iter().flatten()).filter(|a| *a.0).map(|a| a.1).collect();
            match &used[..] {
                all if all.iter().all(|v| *v == all[0]) => all[0].clone(),
                [a, b] if !one_ended(rest) => format!("{a} {b}"),
                [a, b, c, d] => format!("{a} {b} / {c} {d}"),
                _ => String::new(),
            }
        }
    })
}

/// Czy nazwa należy do tego modułu.
pub(crate) fn owns(name: &str) -> bool {
    name == "rule-overlap" || split(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Style, style::{self, Context}, values::Units};

    fn styled(css: &[(&str, &str)]) -> Option<Style> {
        let mut s = Style::default();
        let parent = Style::default();
        let cx = Context { units: Units::default(), parent: &parent, step: None };
        css.iter().try_for_each(|(n, v)| style::apply(&mut s, n, v, &cx))?;
        Some(s)
    }

    #[test]
    fn przydzial_wartosci() {
        let s = styled(&[("column-rule-width", "1px, repeat(auto, 2px, 3px), 4px, 5px"), ("row-rule-width", "1px, repeat(2, 2px, 3px)")]).unwrap();
        let widths = |row, count| (0..count).map(|i| s.rare.rule_lines(row).nth(i, count).0 as u32).collect::<Vec<_>>();
        assert_eq!(widths(false, 6), [1, 2, 3, 2, 4, 5]);
        assert_eq!(widths(false, 2), [1, 4]);
        assert_eq!(widths(true, 7), [1, 2, 3, 2, 3, 1, 2]);
    }

    #[test]
    fn zapis_i_bledy() {
        let s = styled(&[("rule", "repeat(2, 5px solid red), 1px dotted blue"), ("column-rule-inset", "1px 2px / overlap-join")]).unwrap();
        assert_eq!(s.css("rule").unwrap(), "repeat(2, 5px solid rgb(255, 0, 0)), 1px dotted rgb(0, 0, 255)");
        assert_eq!(s.css("column-rule-inset").unwrap(), "1px 2px / overlap-join overlap-join");
        assert_eq!(s.css("rule-inset").unwrap(), "");
        for bad in ["repeat(0, red)", "repeat(auto, red), repeat(auto, red)", "repeat(auto, )", ""] {
            assert!(styled(&[("rule", bad)]).is_none(), "{bad}");
        }
    }
}
