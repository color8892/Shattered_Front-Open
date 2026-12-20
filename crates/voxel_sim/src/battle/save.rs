//! M4-10. Sparse snapshots of edited bricks plus an ordered command journal.
//! Rebuild transient simulation state by replay, then verify the snapshot
//! before handing the restored world to the live runner.
use super::{Battle, Demolition, Order, TickCommand};
use lz4_flex::block::{compress, decompress_into};
use rayon::prelude::*;
use rustc_hash::FxHasher;
use std::hash::Hasher;

pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_TICKS: u64 = 324000;
const MAX_ORDERS: usize = 65536;
const MAGIC: &[u8; 8] = b"VRTS4A01";
fn hash(data: &[u8]) -> u64 {
    let mut h = FxHasher::default();
    h.write(data);
    h.finish()
}

#[derive(Default)]
pub struct Journal {
    pub first: u64,
    pub last: u64,
    log: Vec<TickCommand<Order>>,
    digest: u64,
    pages: Vec<(u32, Vec<u8>)>,
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    let (value, rest) = data.split_at_checked(n).ok_or("truncated save")?;
    *data = rest;
    Ok(value)
}
fn number(data: &mut &[u8]) -> Result<u64, String> {
    Ok(u64::from_le_bytes(
        take(data, 8)?.try_into().map_err(|_| "integer")?,
    ))
}

impl Journal {
    pub fn record(&mut self, tick: u64, orders: &[TickCommand<Order>]) -> Result<(), &'static str> {
        if tick == 0
            || tick == u64::MAX
            || (self.last != 0 && tick != self.last + 1)
            || orders.len() > 32
            || self.log.len() + orders.len() > MAX_ORDERS
            || orders.iter().any(|o| o.tick != tick || !o.cmd.valid())
        {
            return Err("invalid journal sequence or capacity");
        }
        if self.first == 0 {
            self.first = tick;
        }
        if tick - self.first >= MAX_TICKS {
            return Err("journal time limit");
        }
        self.last = tick;
        self.log.extend_from_slice(orders);
        Ok(())
    }
    pub fn orders(&self, tick: u64) -> &[TickCommand<Order>] {
        let start = self.log.partition_point(|o| o.tick < tick);
        let end = self.log.partition_point(|o| o.tick <= tick);
        &self.log[start..end]
    }
    pub fn encode(
        &self,
        battle: &Battle,
        damage: &Demolition,
        mode: u8,
    ) -> Result<Vec<u8>, String> {
        if self.first == 0 || battle.snapshot().tick != self.last {
            return Err("save tick mismatch".into());
        }
        let image = damage.storage().image();
        let changed = damage.storage().private_ids();
        let pages: Vec<_> = battle.pool.install(|| {
            changed
                .par_iter()
                .map(|&id| {
                    let page = &image.dense[(image.word(id) & crate::map::bricks::MASK) as usize];
                    (id as u32, compress(page))
                })
                .collect()
        });
        self.pack(mode, battle.state_hash(damage), &pages)
    }
    fn pack(&self, mode: u8, digest: u64, pages: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
        if pages.len() > 4096 {
            return Err("too many private pages".into());
        }
        let mut out = MAGIC.to_vec();
        out.push(mode);
        for value in [
            self.first,
            self.last,
            digest,
            self.log.len() as u64,
            pages.len() as u64,
        ] {
            out.extend(value.to_le_bytes());
        }
        for row in &self.log {
            let encoded = ron::ser::to_string(&row.cmd).map_err(|e| e.to_string())?;
            out.extend(row.tick.to_le_bytes());
            out.extend((encoded.len() as u64).to_le_bytes());
            out.extend(encoded.as_bytes());
        }
        for (id, bytes) in pages {
            out.extend(u64::from(*id).to_le_bytes());
            out.extend((bytes.len() as u64).to_le_bytes());
            out.extend(bytes);
        }
        out.extend(hash(&out).to_le_bytes());
        if out.len() > MAX_BYTES {
            return Err("save too large".into());
        }
        Ok(out)
    }
    pub fn decode(bytes: &[u8], mode: u8) -> Result<Self, String> {
        if !(57..=MAX_BYTES).contains(&bytes.len()) {
            return Err("invalid file length".into());
        }
        let (mut data, mut sum) = bytes.split_at(bytes.len() - 8);
        if hash(data) != number(&mut sum)?
            || take(&mut data, 8)? != MAGIC
            || take(&mut data, 1)? != [mode]
        {
            return Err("bad checksum, version or battle mode".into());
        }
        let first = number(&mut data)?;
        let last = number(&mut data)?;
        let digest = number(&mut data)?;
        let count = number(&mut data)?;
        let pages = number(&mut data)?;
        if first == 0
            || first > last
            || last == u64::MAX
            || last - first >= MAX_TICKS
            || count > MAX_ORDERS as u64
            || pages > 4096
        {
            return Err("invalid save bounds".into());
        }
        let mut result = Self {
            first,
            last,
            digest,
            ..Self::default()
        };
        let mut prev = first;
        let mut per_tick = 0;
        for _ in 0..count {
            let tick = number(&mut data)?;
            let len = number(&mut data)?;
            per_tick = if tick == prev { per_tick + 1 } else { 1 };
            if tick < prev || tick > last || per_tick > 32 || len > 1024 {
                return Err("bad command boundary".into());
            }
            let cmd: Order =
                ron::de::from_bytes(take(&mut data, len as usize)?).map_err(|e| e.to_string())?;
            if !cmd.valid() {
                return Err("invalid saved order".into());
            }
            result.log.push(TickCommand { tick, cmd });
            prev = tick;
        }
        for _ in 0..pages {
            let id = number(&mut data)?;
            let len = number(&mut data)?;
            if len > 4200
                || id >= u64::from(crate::map::HEIGHT / crate::map::TILE) * 250_000
                || result.pages.last().is_some_and(|p| u64::from(p.0) >= id)
            {
                return Err("bad brick".into());
            }
            let mut page = vec![0; 4096];
            if decompress_into(take(&mut data, len as usize)?, &mut page)
                .map_err(|e| e.to_string())?
                != 4096
            {
                return Err("short page".into());
            }
            result.pages.push((id as u32, page));
        }
        if !data.is_empty() {
            return Err("trailing data".into());
        }
        Ok(result)
    }
    pub fn verify(&self, battle: &Battle, damage: &Demolition) -> Result<(), String> {
        if self.digest != battle.state_hash(damage) || self.last != battle.snapshot().tick {
            return Err("world state differs from save".into());
        }
        let image = damage.storage().image();
        let ids = damage.storage().private_ids();
        if ids.len() != self.pages.len()
            || !ids.iter().zip(&self.pages).all(|(&id, (wanted, page))| {
                id == *wanted as usize
                    && image.dense[(image.word(id) & crate::map::bricks::MASK) as usize].as_slice()
                        == page
            })
        {
            return Err("terrain differs from save".into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bayonet_journal_preserves_toggle_sequence_and_rejects_foreign_mask() {
        let mut journal = Journal::default();
        let toggles = [3, 1].map(|mask| TickCommand {
            tick: 7,
            cmd: Order::Bayonet { mask },
        });
        journal.record(7, &toggles).unwrap();
        journal.record(8, &[]).unwrap();
        let end = [TickCommand {
            tick: 9,
            cmd: Order::Bayonet { mask: 2 },
        }];
        journal.record(9, &end).unwrap();
        let bytes = journal.pack(1, 42, &[]).unwrap();
        let restored = Journal::decode(&bytes, 1).unwrap();
        assert_eq!(restored.orders(7), &toggles);
        assert!(restored.orders(8).is_empty());
        assert_eq!(restored.orders(9), &end);
        assert_eq!(restored.pack(1, 42, &[]).unwrap(), bytes);
        // Even a correctly checksummed packet cannot command the opposing side.
        journal.log[0].cmd = Order::Bayonet {
            mask: 1 << super::super::RED,
        };
        assert!(Journal::decode(&journal.pack(1, 42, &[]).unwrap(), 1).is_err());
    }
    #[test]
    fn tall_page_roundtrip_and_bounds() {
        let mut j = Journal::default();
        j.record(1, &[]).unwrap();
        let end = (crate::map::HEIGHT / crate::map::TILE) * 250_000;
        let save = |id| j.pack(1, 9, &[(id, compress(&[43; 4096]))]).unwrap();
        let copy = Journal::decode(&save(end - 1), 1).unwrap();
        assert_eq!(copy.pages[0].0, end - 1);
        assert!(Journal::decode(&save(end), 1).is_err());
    }
    #[test]
    fn ordered_roundtrip_and_integrity() {
        let mut j = Journal::default();
        let rows = [
            Order::Begin,
            Order::Move {
                mask: 1,
                at: [53.3, 142.8],
            },
        ]
        .map(|cmd| TickCommand { tick: 42, cmd });
        j.record(42, &rows).unwrap();
        assert!(j.record(44, &[]).is_err());
        j.record(43, &[]).unwrap();
        let mut data = j.pack(1, 9, &[(71, compress(&[3; 4096]))]).unwrap();
        let copy = Journal::decode(&data, 1).unwrap();
        assert_eq!(copy.orders(42), &rows);
        assert!(copy.orders(43).is_empty());
        assert_eq!(copy.pages[0].1, vec![3; 4096]);
        assert!(Journal::decode(&data, 0).is_err());
        assert!(Journal::decode(&data[..data.len() - 1], 1).is_err());
        data[26] ^= 1;
        assert!(Journal::decode(&data, 1).is_err());
    }
}
