//! Read-only parser for BoltDB (bbolt) files, the format of `portainer.db` (ADR 0009).
//!
//! Layout (little endian): every page starts with a 16-byte header `{id u64, flags u16,
//! count u16, overflow u32}`. Pages 0 and 1 are meta pages; the valid one with the
//! highest transaction id points at the root bucket. Branch elements are
//! `{pos u32, ksize u32, pgid u64}`, leaf elements `{flags u32, pos u32, ksize u32,
//! vsize u32}`, with `pos` relative to the element itself. A leaf value flagged as a
//! bucket holds `{root u64, sequence u64}`; `root == 0` means the bucket's single leaf
//! page follows inline.

use std::collections::BTreeMap;

const PAGE_HEADER: usize = 16;
const BRANCH_ELEMENT: usize = 16;
const LEAF_ELEMENT: usize = 16;
const BUCKET_HEADER: usize = 16;
const MAGIC: u32 = 0xED0C_DAED;
const BRANCH: u16 = 0x01;
const LEAF: u16 = 0x02;
const META: u16 = 0x04;
const BUCKET_LEAF_FLAG: u32 = 0x01;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BoltError {
    #[error("not a BoltDB file")]
    NotBolt,
    #[error("no valid meta page")]
    NoMeta,
    #[error("corrupt file: {0}")]
    Corrupt(String),
    #[error("bucket not found: {0}")]
    NoBucket(String),
}

fn corrupt(what: impl Into<String>) -> BoltError {
    BoltError::Corrupt(what.into())
}

fn u16_at(b: &[u8], o: usize) -> Result<u16, BoltError> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| corrupt("short read"))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, BoltError> {
    b.get(o..o + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes).ok_or_else(|| corrupt("short read"))
}

fn u64_at(b: &[u8], o: usize) -> Result<u64, BoltError> {
    b.get(o..o + 8).and_then(|s| s.try_into().ok()).map(u64::from_le_bytes).ok_or_else(|| corrupt("short read"))
}

fn fnv64a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// An opened database (the whole file in memory: portainer.db files are small).
#[derive(Debug)]
pub struct Bolt {
    data: Vec<u8>,
    page_size: usize,
    root: u64,
}

/// A bucket's root: a page id, or an inline leaf page.
#[derive(Debug, Clone, Copy)]
enum Root<'a> {
    Page(u64),
    Inline(&'a [u8]),
}

/// One key of a bucket: a value or a nested bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Value(Vec<u8>),
    Bucket,
}

impl Bolt {
    pub fn open(data: Vec<u8>) -> Result<Self, BoltError> {
        if data.len() < PAGE_HEADER + 64 || u32_at(&data, PAGE_HEADER)? != MAGIC {
            return Err(BoltError::NotBolt);
        }
        let page_size = u32_at(&data, PAGE_HEADER + 8)? as usize;
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(corrupt("page size"));
        }
        let mut best: Option<(u64, u64)> = None; // (txid, root)
        for p in 0..2 {
            let base = p * page_size;
            let Some(page) = data.get(base..base + PAGE_HEADER + 64) else { continue };
            let m = &page[PAGE_HEADER..];
            if u16_at(page, 8)? & META == 0 || u32_at(m, 0)? != MAGIC || u32_at(m, 4)? != 2 {
                continue;
            }
            if fnv64a(&m[..56]) != u64_at(m, 56)? {
                continue;
            }
            let (root, txid) = (u64_at(m, 16)?, u64_at(m, 48)?);
            if best.is_none_or(|(t, _)| txid > t) {
                best = Some((txid, root));
            }
        }
        let (_, root) = best.ok_or(BoltError::NoMeta)?;
        Ok(Self { data, page_size, root })
    }

    pub fn open_file(path: &std::path::Path) -> std::io::Result<Result<Self, BoltError>> {
        Ok(Self::open(std::fs::read(path)?))
    }

    /// The bytes of page `id` including its overflow pages.
    fn page(&self, id: u64) -> Result<&[u8], BoltError> {
        let start = usize::try_from(id).map_err(|_| corrupt("page id"))? * self.page_size;
        let head =
            self.data.get(start..start + PAGE_HEADER).ok_or_else(|| corrupt(format!("page {id} out of range")))?;
        let overflow = u32_at(head, 12)? as usize;
        let end = start + (overflow + 1) * self.page_size;
        self.data.get(start..end.min(self.data.len())).ok_or_else(|| corrupt(format!("page {id} out of range")))
    }

    /// Visits every leaf element under `root` in key order.
    fn walk<'a>(
        &'a self,
        root: Root<'a>,
        depth: usize,
        f: &mut dyn FnMut(&'a [u8], &'a [u8], bool) -> Result<(), BoltError>,
    ) -> Result<(), BoltError> {
        if depth > 64 {
            return Err(corrupt("tree too deep"));
        }
        let page = match root {
            Root::Page(id) => self.page(id)?,
            Root::Inline(p) => p,
        };
        let flags = u16_at(page, 8)?;
        let count = u16_at(page, 10)? as usize;
        if flags & BRANCH != 0 {
            for i in 0..count {
                let e = PAGE_HEADER + i * BRANCH_ELEMENT;
                self.walk(Root::Page(u64_at(page, e + 8)?), depth + 1, f)?;
            }
        } else if flags & LEAF != 0 {
            for i in 0..count {
                let e = PAGE_HEADER + i * LEAF_ELEMENT;
                let (eflags, pos, ksize, vsize) = (
                    u32_at(page, e)?,
                    u32_at(page, e + 4)? as usize,
                    u32_at(page, e + 8)? as usize,
                    u32_at(page, e + 12)? as usize,
                );
                let k0 = e + pos;
                let key = page.get(k0..k0 + ksize).ok_or_else(|| corrupt("key out of page"))?;
                let value = page.get(k0 + ksize..k0 + ksize + vsize).ok_or_else(|| corrupt("value out of page"))?;
                f(key, value, eflags & BUCKET_LEAF_FLAG != 0)?;
            }
        } else {
            return Err(corrupt(format!("unexpected page flags {flags:#x}")));
        }
        Ok(())
    }

    fn bucket_root(value: &[u8]) -> Result<Root<'_>, BoltError> {
        let root = u64_at(value, 0)?;
        if root == 0 {
            Ok(Root::Inline(value.get(BUCKET_HEADER..).ok_or_else(|| corrupt("inline bucket"))?))
        } else {
            Ok(Root::Page(root))
        }
    }

    /// Resolves a bucket path such as `["outer", "inner"]`.
    fn find(&self, path: &[&str]) -> Result<Root<'_>, BoltError> {
        let mut root = Root::Page(self.root);
        for name in path {
            let mut found = None;
            self.walk(root, 0, &mut |k, v, is_bucket| {
                if is_bucket && k == name.as_bytes() {
                    found = Some(v);
                }
                Ok(())
            })?;
            let v = found.ok_or_else(|| BoltError::NoBucket(path.join("/")))?;
            root = Self::bucket_root(v)?;
        }
        Ok(root)
    }

    /// Names of the top-level buckets (or of the buckets nested in `path`).
    pub fn buckets(&self, path: &[&str]) -> Result<Vec<String>, BoltError> {
        let mut out = Vec::new();
        self.walk(self.find(path)?, 0, &mut |k, _, is_bucket| {
            if is_bucket {
                out.push(String::from_utf8_lossy(k).into_owned());
            }
            Ok(())
        })?;
        Ok(out)
    }

    /// Every entry of a bucket, in key order.
    pub fn entries(&self, path: &[&str]) -> Result<BTreeMap<Vec<u8>, Entry>, BoltError> {
        let mut out = BTreeMap::new();
        self.walk(self.find(path)?, 0, &mut |k, v, is_bucket| {
            out.insert(k.to_vec(), if is_bucket { Entry::Bucket } else { Entry::Value(v.to_vec()) });
            Ok(())
        })?;
        Ok(out)
    }

    /// One value.
    pub fn get(&self, path: &[&str], key: &[u8]) -> Result<Option<Vec<u8>>, BoltError> {
        Ok(match self.entries(path)?.remove(key) {
            Some(Entry::Value(v)) => Some(v),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_bolt_data() {
        assert_eq!(Bolt::open(vec![0u8; 8192]).unwrap_err(), BoltError::NotBolt);
        assert_eq!(Bolt::open(b"SQLite format 3".to_vec()).unwrap_err(), BoltError::NotBolt);
    }

    #[test]
    fn fnv_matches_reference_vectors() {
        assert_eq!(fnv64a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
