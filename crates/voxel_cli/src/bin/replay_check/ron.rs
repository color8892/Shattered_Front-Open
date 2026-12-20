//! Version 1 accepts the line-oriented subset emitted below. No general RON
//! evaluation, extensions, auto-reordering, unknown fields or implicit defaults.
use voxel_shared::protocol::{SimCommand, TickCommand};
use voxel_sim::{
    map::{SIDE, TERRAIN_HEIGHT as HEIGHT},
    replay::Identity,
};

const MAX_TICKS: usize = 216_000;
const MAX_COMMANDS: usize = 65_536;
const MAGIC: &str = "magic: \"VXRPL\",";
const VERSION: &str = "format_version: 1,";
const SCALE: &str = "voxel_mm: 125,";
const CODEC: &str = "compression: None,";

fn dimensions() -> String {
    format!("dimensions: ({SIDE}, {SIDE}, {HEIGHT}),")
}

#[derive(Debug, PartialEq)]
pub(super) struct Tape {
    pub(super) identity: Identity,
    pub(super) seed: u64,
    pub(super) commands: Vec<TickCommand>,
    pub(super) hashes: Vec<u64>,
}

fn action(s: &str) -> Result<SimCommand, String> {
    use SimCommand::*;
    Ok(match s {
        "ToggleDrive" => ToggleDrive,
        "ToggleBuilding" => ToggleBuilding,
        "CenterTurret" => CenterTurret,
        "Reset" => Reset,
        _ => TurnTurret(
            s.strip_prefix("TurnTurret(")
                .and_then(|tail| tail.strip_suffix(')'))
                .and_then(|n| n.parse::<i8>().ok())
                .ok_or("unknown replay action or invalid turn")?,
        ),
    })
}

fn hex(field: &str) -> Result<u64, String> {
    let digits = field
        .strip_prefix("0x")
        .and_then(|s| s.strip_suffix(','))
        .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("expected 16 hexadecimal digits")?;
    u64::from_str_radix(digits, 16).map_err(|e| e.to_string())
}

struct Reader<'a>(std::str::Lines<'a>);

impl<'a> Reader<'a> {
    fn next(&mut self) -> Result<&'a str, String> {
        self.0
            .next()
            .map(str::trim)
            .ok_or_else(|| "truncated replay".into())
    }
    fn exact(&mut self, expected: &str) -> Result<(), String> {
        if self.next()? != expected {
            return Err(format!("incompatible replay: expected {expected}"));
        }
        Ok(())
    }
    fn field(&mut self, key: &str) -> Result<&'a str, String> {
        self.next()?
            .strip_prefix(key)
            .ok_or_else(|| format!("missing {key}"))
    }
}

impl Tape {
    pub(super) fn encode(&self) -> String {
        let mut out = format!(
            "(\n    {MAGIC}\n    {VERSION}\n    {}\n    {SCALE}\n    {CODEC}\n    \
             map_hash: 0x{:016x},\n    palette_rules_hash: 0x{:016x},\n    \
             sim_seed: 0x{:016x},\n    ticks: {},\n    commands: [\n",
            dimensions(),
            self.identity.map_hash,
            self.identity.palette_rules_hash,
            self.seed,
            self.hashes.len()
        );
        for group in self.commands.chunk_by(|a, b| a.tick == b.tick) {
            out.push_str(&format!(
                "        (tick_index: {}, actions: [",
                group[0].tick
            ));
            for (i, c) in group.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("{:?}", c.cmd));
            }
            out.push_str("]),\n");
        }
        out.push_str("    ],\n    state_hashes: [\n");
        for hash in &self.hashes {
            out.push_str(&format!("        0x{hash:016x},\n"));
        }
        out.push_str("    ],\n)\n");
        out
    }

    pub(super) fn decode(text: &str) -> Result<Self, String> {
        let mut r = Reader(text.lines());
        for expected in ["(", MAGIC, VERSION, &dimensions(), SCALE, CODEC] {
            r.exact(expected)?;
        }
        let identity = Identity {
            map_hash: hex(r.field("map_hash: ")?)?,
            palette_rules_hash: hex(r.field("palette_rules_hash: ")?)?,
        };
        let seed = hex(r.field("sim_seed: ")?)?;
        let ticks = r
            .field("ticks: ")?
            .strip_suffix(',')
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| (1..=MAX_TICKS).contains(n))
            .ok_or("invalid replay length")?;
        r.exact("commands: [")?;
        let mut commands = Vec::new();
        let mut last = 0;
        loop {
            let line = r.next()?;
            if line == "]," {
                break;
            }
            let (index, items) = line
                .strip_prefix("(tick_index: ")
                .and_then(|s| s.strip_suffix("]),"))
                .and_then(|s| s.split_once(", actions: ["))
                .ok_or("malformed command group")?;
            let tick = index.parse::<u64>().map_err(|_| "invalid tick_index")?;
            if tick <= last || tick > ticks as u64 {
                return Err(format!("tick_index {tick} out of order or outside replay"));
            }
            last = tick;
            for item in items.split(", ") {
                if commands.len() >= MAX_COMMANDS {
                    return Err("too many commands".into());
                }
                commands.push(TickCommand {
                    tick,
                    cmd: action(item)?,
                });
            }
        }
        r.exact("state_hashes: [")?;
        let hashes = (0..ticks)
            .map(|_| hex(r.next()?))
            .collect::<Result<_, _>>()?;
        r.exact("],")?;
        r.exact(")")?;
        if r.0.next().is_some() {
            return Err("trailing replay data".into());
        }
        Ok(Self {
            identity,
            seed,
            commands,
            hashes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Tape {
        use SimCommand::*;
        Tape {
            identity: Identity {
                map_hash: 7,
                palette_rules_hash: 42,
            },
            seed: u64::MAX,
            commands: [
                (1, TurnTurret(-3)),
                (1, ToggleDrive),
                (2, ToggleBuilding),
                (3, Reset),
                (4, CenterTurret),
            ]
            .map(|(tick, cmd)| TickCommand { tick, cmd })
            .to_vec(),
            hashes: vec![1, 2, 3, 4],
        }
    }

    #[test]
    fn strict_groups_preserve_same_tick_fifo_and_crlf() {
        let tape = sample();
        let encoded = tape.encode().replace('\n', "\r\n");
        assert_eq!(Tape::decode(&encoded).unwrap(), tape);
        let mut empty = sample();
        empty.commands.clear();
        assert_eq!(Tape::decode(&empty.encode()).unwrap(), empty);
    }

    #[test]
    fn reject_bad_headers_unknown_actions_missing_hashes_and_tick_order() {
        let text = sample().encode();
        for (a, b) in [
            ("VXRPL", "VXMAP"),
            ("version: 1", "version: 2"),
            ("8000", "8001"),
            ("125", "124"),
            ("compression: None", "compression: Unknown"),
            ("tick_index: 1", "tick_index: 0"),
            ("tick_index: 2", "tick_index: 1"),
            ("tick_index: 4", "tick_index: 5"),
            ("TurnTurret(-3)", "TurnTurret(-129)"),
            ("ToggleDrive", "Jump"),
            ("ticks: 4", "ticks: 5"),
            ("ticks: 4", "ticks: 3"),
            ("ticks: 4", "ticks: 999999999"),
        ] {
            assert!(Tape::decode(&text.replace(a, b)).is_err(), "{a} => {b}");
        }
        assert!(Tape::decode(&text[..text.len() - 2]).is_err());
        assert!(Tape::decode(&(text + "more")).is_err());
    }
}
