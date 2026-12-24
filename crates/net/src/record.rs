//! Lista w pliku tekstowym: jeden wpis w wierszu, pola rozdzielone tabulatorem.

/// Składa wiersz bez znaku końca.
pub fn line(fields: &[&str]) -> String {
    let mut out = String::new();
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        for c in f.chars() {
            match c {
                '\\' => out += "\\\\",
                '\t' => out += "\\t",
                '\n' => out += "\\n",
                '\r' => out += "\\r",
                c => out.push(c),
            }
        }
    }
    out
}

/// Rozkłada wiersz na pola.
pub fn fields(line: &str) -> Vec<String> {
    let field = |f: &str| {
        let mut out = String::with_capacity(f.len());
        let mut chars = f.chars();
        while let Some(c) = chars.next() {
            out.push(match c {
                '\\' => match chars.next() {
                    Some('t') => '\t',
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some(c) => c,
                    None => break,
                },
                c => c,
            });
        }
        out
    };
    line.split('\t').map(field).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn tam_i_z_powrotem() {
        let all = ["", "a\tb", "c\\t\\", "żółw\r\n", ""];
        let line = super::line(&all);
        assert!(!line.contains('\n'));
        assert_eq!(super::fields(&line), all);
        assert_eq!(super::fields("a\\"), ["a"]);
    }
}
