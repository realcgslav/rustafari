//! Liczby BigInt: znak i moduł w cyfrach 32-bitowych, od najmłodszej.

use std::cmp::Ordering;

/// Granica rozmiaru: 2^20 bitów. Chroni przed zawieszeniem na mnożeniu
/// kwadratowym, a kryptografia na stronach mieści się w kilku tysiącach bitów.
pub const MAX_BITS: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt {
    neg: bool,
    mag: Vec<u32>,
}

/// Wynik nie mieści się w dozwolonym rozmiarze.
#[derive(Debug)]
pub struct TooBig;
type Res = Result<BigInt, TooBig>;

impl BigInt {
    pub fn zero() -> BigInt {
        BigInt { neg: false, mag: Vec::new() }
    }
    fn new(neg: bool, mut mag: Vec<u32>) -> BigInt {
        while mag.last() == Some(&0) {
            mag.pop();
        }
        BigInt { neg: neg && !mag.is_empty(), mag }
    }
    fn check(self) -> Res {
        if self.mag.len() * 32 > MAX_BITS { Err(TooBig) } else { Ok(self) }
    }
    pub fn from_i64(i: i64) -> BigInt {
        let m = i.unsigned_abs();
        BigInt::new(i < 0, vec![m as u32, (m >> 32) as u32])
    }
    pub fn from_u64(m: u64) -> BigInt {
        BigInt::new(false, vec![m as u32, (m >> 32) as u32])
    }
    /// `f` musi być liczbą całkowitą.
    pub fn from_f64(f: f64) -> BigInt {
        if f == 0.0 {
            return BigInt::zero();
        }
        let bits = f.abs().to_bits();
        let exp = (bits >> 52) as i32 - 1075;
        let m = (bits & ((1 << 52) - 1)) | 1 << 52;
        let b = BigInt::from_u64(if exp < 0 { m >> -exp } else { m });
        let mut r = if exp > 0 { b.shl_mag(exp as usize) } else { b };
        r.neg = f < 0.0;
        r
    }
    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }
    pub fn is_neg(&self) -> bool {
        self.neg
    }
    pub fn bytes(&self) -> usize {
        self.mag.len() * 4
    }
    pub fn bits(&self) -> usize {
        self.mag.last().map_or(0, |t| self.mag.len() * 32 - t.leading_zeros() as usize)
    }
    /// Najbliższa liczba zmiennoprzecinkowa, remisy do parzystej.
    pub fn to_f64(&self) -> f64 {
        let n = self.bits();
        if n > 1024 {
            return if self.neg { f64::NEG_INFINITY } else { f64::INFINITY };
        }
        let m = if n <= 64 {
            self.low_u64() as f64
        } else {
            let sh = n - 64;
            let top = self.shr_mag(sh);
            // Bit "lepki" zachowuje informację o obciętej reszcie.
            let sticky = (0..sh).any(|i| self.mag[i / 32] >> (i % 32) & 1 != 0);
            (top.low_u64() | sticky as u64) as f64 * 2f64.powi(sh as i32)
        };
        if self.neg { -m } else { m }
    }
    fn low_u64(&self) -> u64 {
        self.mag.first().copied().unwrap_or(0) as u64 | (self.mag.get(1).copied().unwrap_or(0) as u64) << 32
    }
    /// Wartość modulo 2^64.
    pub fn to_u64_wrap(&self) -> u64 {
        if self.neg { self.low_u64().wrapping_neg() } else { self.low_u64() }
    }
    pub fn parse(digits: &[u8], radix: u32) -> Option<BigInt> {
        // Najgorszy przypadek to 5 bitów na cyfrę.
        if digits.is_empty() || digits.len() > MAX_BITS {
            return None;
        }
        let mut mag: Vec<u32> = Vec::new();
        let per = if radix == 10 { 9 } else { 4 };
        for chunk in digits.chunks(per) {
            let mut carry = 0u64;
            let mut mul = 1u64;
            for &c in chunk {
                carry = carry * radix as u64 + (c as char).to_digit(radix)? as u64;
                mul *= radix as u64;
            }
            for d in mag.iter_mut() {
                let x = *d as u64 * mul + carry;
                *d = x as u32;
                carry = x >> 32;
            }
            if carry != 0 {
                mag.push(carry as u32);
            }
        }
        BigInt::new(false, mag).check().ok()
    }
    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.is_zero() {
            return "0".into();
        }
        // Dzielimy przez największą potęgę podstawy mieszczącą się w 32 bitach.
        let (mut per, mut chunk) = (0, 1u64);
        while chunk * radix as u64 <= u32::MAX as u64 {
            chunk *= radix as u64;
            per += 1;
        }
        let mut m = self.mag.clone();
        let mut out: Vec<u8> = Vec::new();
        while !m.is_empty() {
            let mut rem = 0u64;
            for d in m.iter_mut().rev() {
                let x = rem << 32 | *d as u64;
                *d = (x / chunk) as u32;
                rem = x % chunk;
            }
            while m.last() == Some(&0) {
                m.pop();
            }
            for _ in 0..per {
                if m.is_empty() && rem == 0 {
                    break;
                }
                out.push(std::char::from_digit((rem % radix as u64) as u32, radix).unwrap_or('0') as u8);
                rem /= radix as u64;
            }
        }
        if self.neg {
            out.push(b'-');
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    }

    fn cmp_mag(&self, o: &BigInt) -> Ordering {
        self.mag.len().cmp(&o.mag.len()).then_with(|| self.mag.iter().rev().cmp(o.mag.iter().rev()))
    }
    pub fn cmp(&self, o: &BigInt) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.cmp_mag(o),
            (true, true) => o.cmp_mag(self),
        }
    }
    /// Porównanie z liczbą; `None` dla NaN.
    pub fn cmp_f64(&self, f: f64) -> Option<Ordering> {
        if f.is_nan() {
            return None;
        }
        if f.is_infinite() {
            return Some(if f > 0.0 { Ordering::Less } else { Ordering::Greater });
        }
        let t = f.trunc();
        Some(self.cmp(&BigInt::from_f64(t)).then(if f > t {
            Ordering::Less
        } else if f < t {
            Ordering::Greater
        } else {
            Ordering::Equal
        }))
    }
    pub fn negate(&self) -> BigInt {
        BigInt::new(!self.neg, self.mag.clone())
    }
    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
        let mut out = Vec::with_capacity(a.len() + 1);
        let mut c = 0u64;
        for (i, &x) in a.iter().enumerate() {
            c += x as u64 + b.get(i).copied().unwrap_or(0) as u64;
            out.push(c as u32);
            c >>= 32;
        }
        out.push(c as u32);
        out
    }
    /// |a| - |b| przy |a| >= |b|.
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut borrow = 0i64;
        a.iter()
            .enumerate()
            .map(|(i, &x)| {
                let d = x as i64 - b.get(i).copied().unwrap_or(0) as i64 + borrow;
                borrow = d >> 32;
                d as u32
            })
            .collect()
    }
    pub fn add(&self, o: &BigInt) -> Res {
        if self.neg == o.neg {
            return BigInt::new(self.neg, Self::add_mag(&self.mag, &o.mag)).check();
        }
        Ok(match self.cmp_mag(o) {
            Ordering::Less => BigInt::new(o.neg, Self::sub_mag(&o.mag, &self.mag)),
            _ => BigInt::new(self.neg, Self::sub_mag(&self.mag, &o.mag)),
        })
    }
    pub fn sub(&self, o: &BigInt) -> Res {
        self.add(&o.negate())
    }
    pub fn mul(&self, o: &BigInt) -> Res {
        if (self.mag.len() + o.mag.len()) * 32 > MAX_BITS + 64 {
            return Err(TooBig);
        }
        let mut out = vec![0u32; self.mag.len() + o.mag.len() + 1];
        for (i, &x) in self.mag.iter().enumerate() {
            let mut c = 0u64;
            for (j, &y) in o.mag.iter().enumerate() {
                c += x as u64 * y as u64 + out[i + j] as u64;
                out[i + j] = c as u32;
                c >>= 32;
            }
            out[i + o.mag.len()] = c as u32;
        }
        BigInt::new(self.neg != o.neg, out).check()
    }
    /// Iloraz i reszta z obcięciem w stronę zera. `None` przy dzieleniu przez zero.
    pub fn div_rem(&self, o: &BigInt) -> Option<(BigInt, BigInt)> {
        if o.is_zero() {
            return None;
        }
        if self.cmp_mag(o) == Ordering::Less {
            return Some((BigInt::zero(), self.clone()));
        }
        let (q, r) = if o.mag.len() == 1 {
            let d = o.mag[0] as u64;
            let mut rem = 0u64;
            let mut q = self.mag.clone();
            for x in q.iter_mut().rev() {
                let v = rem << 32 | *x as u64;
                *x = (v / d) as u32;
                rem = v % d;
            }
            (q, vec![rem as u32])
        } else {
            Self::knuth(&self.mag, &o.mag)
        };
        Some((BigInt::new(self.neg != o.neg, q), BigInt::new(self.neg, r)))
    }
    /// Algorytm D Knutha.
    fn knuth(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let s = b[b.len() - 1].leading_zeros() as usize;
        let v = BigInt::new(false, b.to_vec()).shl_mag(s).mag;
        let mut u = BigInt::new(false, a.to_vec()).shl_mag(s).mag;
        u.resize(a.len() + 1, 0);
        let n = v.len();
        let m = u.len() - n - 1;
        let (v1, v2) = (v[n - 1] as u64, v[n - 2] as u64);
        let mut q = vec![0u32; m + 1];
        for j in (0..=m).rev() {
            let num = (u[j + n] as u64) << 32 | u[j + n - 1] as u64;
            let (mut qh, mut rh) = (num / v1, num % v1);
            while qh >> 32 != 0 || qh * v2 > (rh << 32 | u[j + n - 2] as u64) {
                qh -= 1;
                rh += v1;
                if rh >> 32 != 0 {
                    break;
                }
            }
            let (mut borrow, mut carry) = (0i64, 0u64);
            for i in 0..n {
                carry += qh * v[i] as u64;
                let t = u[i + j] as i64 - (carry & 0xFFFF_FFFF) as i64 + borrow;
                u[i + j] = t as u32;
                borrow = t >> 32;
                carry >>= 32;
            }
            let t = u[j + n] as i64 - carry as i64 + borrow;
            u[j + n] = t as u32;
            if t < 0 {
                qh -= 1;
                let mut c = 0u64;
                for i in 0..n {
                    c += u[i + j] as u64 + v[i] as u64;
                    u[i + j] = c as u32;
                    c >>= 32;
                }
                u[j + n] = u[j + n].wrapping_add(c as u32);
            }
            q[j] = qh as u32;
        }
        (q, BigInt::new(false, u).shr_mag(s).mag)
    }
    /// Potęga; wykładnik nieujemny.
    pub fn pow(&self, e: &BigInt) -> Res {
        if e.is_zero() {
            return Ok(BigInt::from_i64(1));
        }
        if self.is_zero() || self.mag == [1] {
            let odd = e.mag[0] & 1 == 1;
            return Ok(BigInt::new(self.neg && odd, self.mag.clone()));
        }
        if e.mag.len() > 1 || e.mag[0] as usize > MAX_BITS {
            return Err(TooBig);
        }
        let mut e = e.mag[0];
        let mut base = self.clone();
        let mut r = BigInt::from_i64(1);
        loop {
            if e & 1 == 1 {
                r = r.mul(&base)?;
            }
            e >>= 1;
            if e == 0 {
                return Ok(r);
            }
            base = base.mul(&base)?;
        }
    }
    fn shl_mag(&self, n: usize) -> BigInt {
        let (w, b) = (n / 32, n % 32);
        let mut out = vec![0u32; w];
        let mut c = 0u64;
        for &x in &self.mag {
            c |= (x as u64) << b;
            out.push(c as u32);
            c >>= 32;
        }
        out.push(c as u32);
        BigInt::new(self.neg, out)
    }
    fn shr_mag(&self, n: usize) -> BigInt {
        let (w, b) = (n / 32, n % 32);
        let get = |i: usize| self.mag.get(i).copied().unwrap_or(0) as u64;
        let out = (w..self.mag.len()).map(|i| ((get(i) | get(i + 1) << 32) >> b) as u32).collect();
        BigInt::new(self.neg, out)
    }
    /// Przesunięcie w lewo; ujemne `n` przesuwa w prawo z zaokrągleniem w dół.
    pub fn shl(&self, n: &BigInt) -> Res {
        if self.is_zero() || n.is_zero() {
            return Ok(self.clone());
        }
        let k = if n.mag.len() > 1 { usize::MAX } else { n.mag[0] as usize };
        if !n.neg {
            if k > MAX_BITS {
                return Err(TooBig);
            }
            return self.shl_mag(k).check();
        }
        if k >= self.bits() {
            return Ok(BigInt::from_i64(if self.neg { -1 } else { 0 }));
        }
        let r = self.shr_mag(k);
        let lost = (0..k).any(|i| self.mag[i / 32] >> (i % 32) & 1 != 0);
        if self.neg && lost { r.sub(&BigInt::from_i64(1)) } else { Ok(r) }
    }
    /// Zapis uzupełnieniowy na `n` cyfrach.
    fn twos(&self, n: usize) -> Vec<u32> {
        let mut v = self.mag.clone();
        v.resize(n, 0);
        if self.neg {
            negate_twos(&mut v);
        }
        v
    }
    fn from_twos(mut v: Vec<u32>) -> BigInt {
        let neg = v.last().is_some_and(|t| t >> 31 == 1);
        if neg {
            negate_twos(&mut v);
        }
        BigInt::new(neg, v)
    }
    pub fn bitop(&self, o: &BigInt, f: impl Fn(u32, u32) -> u32) -> BigInt {
        let n = self.mag.len().max(o.mag.len()) + 1;
        let (a, b) = (self.twos(n), o.twos(n));
        Self::from_twos(a.iter().zip(&b).map(|(&x, &y)| f(x, y)).collect())
    }
    pub fn not(&self) -> Res {
        self.negate().sub(&BigInt::from_i64(1))
    }
    /// `BigInt.asUintN` i `BigInt.asIntN`.
    pub fn wrap(&self, bits: u64, signed: bool) -> Res {
        if bits == 0 {
            return Ok(BigInt::zero());
        }
        if bits as usize > self.bits() && !(self.neg && !signed) {
            return Ok(self.clone());
        }
        if bits as usize > MAX_BITS {
            return Err(TooBig);
        }
        let bits = bits as usize;
        let n = bits / 32 + 1;
        let mut v = self.twos(n.max(self.mag.len() + 1));
        v.truncate(n);
        v[bits / 32] &= (1u32 << (bits % 32)).wrapping_sub(1);
        let r = BigInt::new(false, v);
        if signed && r.bits() == bits {
            return r.sub(&BigInt::from_i64(1).shl_mag(bits));
        }
        Ok(r)
    }
}

fn negate_twos(v: &mut [u32]) {
    let mut c = true;
    for x in v {
        let (y, o) = (!*x).overflowing_add(c as u32);
        *x = y;
        c = o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(s: &str) -> BigInt {
        match s.strip_prefix('-') {
            Some(s) => b(s).negate(),
            None => BigInt::parse(s.as_bytes(), 10).unwrap(),
        }
    }
    #[test]
    fn dzialania() {
        let x = b("123456789012345678901234567890");
        let y = b("-987654321098765432109");
        assert_eq!(x.mul(&y).unwrap().to_string_radix(10), "-121932631137021795226076817523485749121223746380010");
        let (q, r) = x.div_rem(&y).unwrap();
        assert_eq!(q.mul(&y).unwrap().add(&r).unwrap(), x);
        assert_eq!(b("-5").shl(&b("-1")).unwrap(), b("-3"));
        assert_eq!(b("-6").bitop(&b("3"), |a, b| a & b), b("2"));
        assert_eq!(b("255").wrap(8, true).unwrap(), b("-1"));
        assert_eq!(b("18446744073709551617").to_f64(), 18446744073709551616.0);
        assert_eq!(BigInt::from_f64(1e21).to_string_radix(10), "1000000000000000000000");
        assert_eq!(b("255").to_string_radix(16), "ff");
    }
}
