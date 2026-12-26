//! Names of servers the way the URL standard reads them. The network and scripts have to agree on them to the letter, or a page
//! could be one site for one of them and another site for the other.

/// Characters that no host may contain.
pub const NOT_IN_HOSTS: &[char] = &['\0', '\t', '\n', '\r', ' ', '#', '/', ':', '<', '>', '?', '@', '[', '\\', ']', '^', '|'];

/// Punycode of one part of a name (RFC 3492).
fn punycode(label: &str) -> Option<String> {
    let chars: Vec<u32> = label.chars().map(u32::from).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128u32, 0u32, 72u32, basic);
    while (done as usize) < chars.len() {
        let m = *chars.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(done + 1)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta += 1;
            }
            if c != n {
                continue;
            }
            let (mut q, mut k) = (delta, 36);
            loop {
                let t = if k <= bias { 1 } else { (k - bias).min(26) };
                if q < t {
                    break;
                }
                out.push(char::from_digit_36(t + (q - t) % (36 - t)));
                q = (q - t) / (36 - t);
                k += 36;
            }
            out.push(char::from_digit_36(q));
            // The threshold follows the spread of the characters.
            delta = if done == basic { delta / 700 } else { delta / 2 };
            delta += delta / (done + 1);
            let mut k = 0;
            while delta > 455 {
                delta /= 35;
                k += 36;
            }
            bias = k + 36 * delta / (delta + 38);
            delta = 0;
            done += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

trait Digit36 {
    fn from_digit_36(d: u32) -> char;
}
impl Digit36 for char {
    fn from_digit_36(d: u32) -> char {
        (if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 }) as char
    }
}

fn ipv4_number(s: &str) -> Option<u64> {
    let (digits, radix) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => (h, 16),
        None if s.len() > 1 && s.starts_with('0') => (&s[1..], 8),
        None => (s, 10),
    };
    if digits.is_empty() { (radix != 10).then_some(0) } else { u64::from_str_radix(digits, radix).ok() }
}

/// `Ok(None)` when the name doesn't look like an IPv4 address.
fn ipv4(host: &str) -> Result<Option<String>, ()> {
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let last = parts.last().unwrap();
    let numeric = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) || (last.starts_with("0x") || last.starts_with("0X")) && ipv4_number(last).is_some();
    if !numeric {
        return Ok(None);
    }
    if parts.len() > 4 {
        return Err(());
    }
    let nums: Vec<u64> = parts.iter().map(|p| ipv4_number(p).ok_or(())).collect::<Result<_, _>>()?;
    let (tail, head) = nums.split_last().unwrap();
    if head.iter().any(|&n| n > 255) || *tail >= 256u64.pow(5 - nums.len() as u32) {
        return Err(());
    }
    let v = head.iter().enumerate().fold(*tail, |v, (i, n)| v + (n << (8 * (3 - i))));
    Ok(Some(std::net::Ipv4Addr::from(v as u32).to_string()))
}

/// The shortest form of an IPv6 address, without a decimal part.
pub fn ipv6(s: &str) -> Option<String> {
    let seg = s.parse::<std::net::Ipv6Addr>().ok()?.segments();
    let (mut best, mut len) = (0, 1);
    let mut i = 0;
    while i < 8 {
        let run = seg[i..].iter().take_while(|&&x| x == 0).count();
        if run > len {
            (best, len) = (i, run);
        }
        i += run.max(1);
    }
    let hex = |s: &[u16]| s.iter().map(|x| format!("{x:x}")).collect::<Vec<_>>().join(":");
    Some(if len > 1 { format!("[{}::{}]", hex(&seg[..best]), hex(&seg[best + len..])) } else { format!("[{}]", hex(&seg)) })
}

/// The host of an address with a server, in its only form: small letters, Punycode, plain numbers.
pub fn host(s: &str) -> Option<String> {
    // Nearly every name is in that form already.
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_');
    if s.bytes().all(plain) && s.rsplit('.').find(|l| !l.is_empty()).is_some_and(|l| !l.starts_with(|c: char| c.is_ascii_digit())) {
        return Some(s.to_owned());
    }
    if let Some(v6) = s.strip_prefix('[') {
        return ipv6(v6.strip_suffix(']')?);
    }
    let raw = String::from_utf8(crate::percent_decode(s)).ok()?;
    let mut labels = Vec::new();
    // Full width letters and ideographic dots mean the same as those of ASCII.
    let raw: String = raw.chars().filter(|&c| c != '\u{AD}').map(|c| match c {
        '\u{3002}' | '\u{FF0E}' | '\u{FF61}' => '.',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap(),
        c => c,
    }).flat_map(char::to_lowercase).collect();
    for l in raw.split('.') {
        labels.push(if l.is_ascii() { l.to_owned() } else { format!("xn--{}", punycode(l)?) });
    }
    let host = labels.join(".");
    if host.is_empty() || host.contains(NOT_IN_HOSTS) || host.contains('%') || host.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    match ipv4(&host) {
        Ok(Some(ip)) => Some(ip),
        Ok(None) => Some(host),
        Err(()) => None,
    }
}
