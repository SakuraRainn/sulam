//! Recursive Length Prefix encoding (Ethereum yellow paper, appendix B):
//! what a signed transaction is made of. Decoding is here for tests that
//! read transactions back.

/// One RLP item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Bytes(Vec<u8>),
    List(Vec<Item>),
}

impl Item {
    /// An unsigned integer: big-endian, no leading zero bytes (0 is empty).
    pub fn uint(n: u128) -> Item {
        Item::uint_bytes(&n.to_be_bytes())
    }

    /// A big-endian integer of any width, leading zero bytes dropped.
    pub fn uint_bytes(b: &[u8]) -> Item {
        Item::Bytes(trim(b).to_vec())
    }

    pub fn bytes(b: &[u8]) -> Item {
        Item::Bytes(b.to_vec())
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Item::Bytes(b) => Some(b),
            Item::List(_) => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Item]> {
        match self {
            Item::List(l) => Some(l),
            Item::Bytes(_) => None,
        }
    }

    /// The item as an unsigned integer, if it is a canonical one that fits.
    pub fn as_uint(&self) -> Option<u128> {
        let b = self.as_bytes()?;
        if b.len() > 16 || b.first() == Some(&0) {
            return None;
        }
        Some(b.iter().fold(0u128, |n, x| (n << 8) | u128::from(*x)))
    }
}

fn trim(b: &[u8]) -> &[u8] {
    let i = b.iter().position(|x| *x != 0).unwrap_or(b.len());
    &b[i..]
}

fn length(out: &mut Vec<u8>, len: usize, short: u8) {
    if len < 56 {
        out.push(short + len as u8);
    } else {
        let be = (len as u64).to_be_bytes();
        let be = trim(&be);
        out.push(short + 55 + be.len() as u8);
        out.extend_from_slice(be);
    }
}

pub fn encode(item: &Item) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(&mut out, item);
    out
}

fn encode_into(out: &mut Vec<u8>, item: &Item) {
    match item {
        Item::Bytes(b) if b.len() == 1 && b[0] < 0x80 => out.push(b[0]),
        Item::Bytes(b) => {
            length(out, b.len(), 0x80);
            out.extend_from_slice(b);
        }
        Item::List(items) => {
            let mut inner = Vec::new();
            for i in items {
                encode_into(&mut inner, i);
            }
            length(out, inner.len(), 0xc0);
            out.extend_from_slice(&inner);
        }
    }
}

/// Decodes one item that fills all of `data`.
pub fn decode(data: &[u8]) -> Option<Item> {
    let (item, used) = decode_one(data)?;
    (used == data.len()).then_some(item)
}

fn decode_one(data: &[u8]) -> Option<(Item, usize)> {
    let first = *data.first()?;
    let long = |n: usize| -> Option<(usize, usize)> {
        let b = data.get(1..1 + n)?;
        if n > 8 {
            return None;
        }
        let len = b.iter().fold(0usize, |a, x| (a << 8) | usize::from(*x));
        Some((1 + n, len))
    };
    let (head, len, list) = match first {
        0x00..=0x7f => return Some((Item::Bytes(vec![first]), 1)),
        0x80..=0xb7 => (1, usize::from(first - 0x80), false),
        0xb8..=0xbf => {
            let (h, l) = long(usize::from(first - 0xb7))?;
            (h, l, false)
        }
        0xc0..=0xf7 => (1, usize::from(first - 0xc0), true),
        0xf8..=0xff => {
            let (h, l) = long(usize::from(first - 0xf7))?;
            (h, l, true)
        }
    };
    let body = data.get(head..head.checked_add(len)?)?;
    if !list {
        return Some((Item::Bytes(body.to_vec()), head + len));
    }
    let mut items = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let (i, used) = decode_one(&body[at..])?;
        items.push(i);
        at += used;
    }
    Some((Item::List(items), head + len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_encodings() {
        // The examples of the yellow paper's appendix B / the Ethereum wiki.
        assert_eq!(encode(&Item::bytes(b"dog")), b"\x83dog");
        assert_eq!(
            encode(&Item::List(vec![Item::bytes(b"cat"), Item::bytes(b"dog")])),
            b"\xc8\x83cat\x83dog"
        );
        assert_eq!(encode(&Item::bytes(b"")), [0x80]);
        assert_eq!(encode(&Item::uint(0)), [0x80]);
        assert_eq!(encode(&Item::uint(15)), [0x0f]);
        assert_eq!(encode(&Item::uint(1024)), [0x82, 0x04, 0x00]);
        assert_eq!(encode(&Item::List(vec![])), [0xc0]);
        let long = vec![b'a'; 60];
        assert_eq!(&encode(&Item::bytes(&long))[..2], &[0xb8, 60]);
    }

    #[test]
    fn decodes_what_it_encodes() {
        let long = vec![b'a'; 300];
        let nested = Item::List(vec![
            Item::uint(1),
            Item::List(vec![Item::bytes(&long), Item::List(vec![])]),
        ]);
        assert_eq!(decode(&encode(&nested)), Some(nested));
        assert_eq!(decode(&[0x83, b'd']), None);
        assert_eq!(decode(&[0x01, 0x02]), None);
        assert_eq!(Item::uint(1024).as_uint(), Some(1024));
        assert_eq!(Item::bytes(&[0, 1]).as_uint(), None);
    }
}
