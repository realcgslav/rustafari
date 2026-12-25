//! Reading numbers from a piece of a file. Everything past the end is `None`.

#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_be_bytes)
    }

    pub fn le16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn le32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    /// The version and the flags at the start of many MP4 boxes.
    pub fn full(&mut self) -> Option<(u8, u32)> {
        self.u32().map(|v| ((v >> 24) as u8, v & 0xFF_FFFF))
    }

    /// A number of 32 or 64 bits, depending on the version of the box.
    pub fn wide(&mut self, long: bool) -> Option<u64> {
        if long { self.u64() } else { self.u32().map(u64::from) }
    }

    /// The next MP4 box: its name and content. A box that claims more than there is gets what there is.
    pub fn mp4_box(&mut self) -> Option<([u8; 4], Bytes<'a>)> {
        let size = self.u32()? as u64;
        let name = self.array()?;
        let body = match size {
            0 => self.0.len() as u64,
            1 => self.u64()?.checked_sub(16)?,
            _ => size.checked_sub(8)?,
        };
        let n = usize::try_from(body).unwrap_or(usize::MAX).min(self.0.len());
        Some((name, Bytes(self.take(n)?)))
    }

    /// The first box of this name inside.
    pub fn find(mut self, name: &[u8; 4]) -> Option<Bytes<'a>> {
        std::iter::from_fn(move || self.mp4_box()).find(|b| b.0 == *name).map(|b| b.1)
    }

    /// An EBML number: the count of leading zeros says how long it is. `marked` keeps the bit that ends them, as in names.
    pub fn vint(&mut self, marked: bool) -> Option<u64> {
        let first = self.u8()?;
        let more = first.leading_zeros() as usize;
        if more > 7 {
            return None;
        }
        let head = if marked { first as u64 } else { first as u64 & (0x7F >> more) };
        let rest = self.take(more)?;
        Some(rest.iter().fold(head, |v, b| v << 8 | *b as u64))
    }

    /// The next EBML element: its name and content.
    pub fn element(&mut self) -> Option<(u32, Bytes<'a>)> {
        let id = self.vint(true)? as u32;
        let size = self.vint(false)?;
        let n = usize::try_from(size).unwrap_or(usize::MAX).min(self.0.len());
        Some((id, Bytes(self.take(n)?)))
    }

    /// The whole content as one number.
    pub fn uint(self) -> u64 {
        self.0.iter().take(8).fold(0, |v, b| v << 8 | *b as u64)
    }

    pub fn float(self) -> f64 {
        match self.0.len() {
            4 => f32::from_bits(self.uint() as u32) as f64,
            8 => f64::from_bits(self.uint()),
            _ => 0.0,
        }
    }
}
