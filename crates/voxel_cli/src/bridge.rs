//! M1-11. The simulation advances only when asked. Stdout is a protocol stream.
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use voxel_shared::protocol::TickCommand;
use voxel_sim::{
    battle::{Battle, Order, objectives::CENTRES},
    destruction::Demolition,
    map::{Map, bricks::BrickMap},
    vox_loader::load_set,
};

const MAX_LINE: u64 = 65536;
const INVALID: (i32, &str) = (-32602, "Invalid params");
type Rpc = Result<Value, (i32, &'static str)>;

#[derive(Default)]
struct Stream {
    rows: Mutex<Vec<Arc<[u8]>>>,
    ready: Condvar,
}
impl Stream {
    fn follow(&self, mut sink: std::net::TcpStream) -> io::Result<()> {
        let mut cursor = 0;
        loop {
            let row = {
                let rows = self.rows.lock().unwrap();
                let (rows, _) = self
                    .ready
                    .wait_timeout_while(rows, Duration::from_secs(1), |r| r.len() == cursor)
                    .unwrap();
                if rows.len() == cursor {
                    drop(rows);
                    sink.set_read_timeout(Some(Duration::from_millis(10)))?;
                    match sink.peek(&mut [0]) {
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                            ) =>
                        {
                            continue;
                        }
                        _ => return Ok(()),
                    }
                }
                rows[cursor].clone()
            };
            sink.write_all(&row)?;
            sink.flush()?;
            cursor += 1;
        }
    }
    fn append(&self, v: Value) {
        let mut bytes = v.to_string().into_bytes();
        bytes.push(b'\n');
        self.rows.lock().unwrap().push(bytes.into());
        self.ready.notify_all();
    }
}

struct Host {
    battle: Battle,
    damage: Demolition,
    opening: String,
    stream: Option<Arc<Stream>>,
}
impl Host {
    fn observe(&self) -> Value {
        let s = self.battle.snapshot();
        let f = self.battle.fog(0);
        let mut units = Vec::new();
        for (id, u) in s.units.iter().enumerate() {
            if !s.visible(id) || u.destroyed {
                continue;
            }
            let mut row = json!({"id":id,"team":u.team,"position":u.body.position,"role":u.role});
            if u.team == 0 {
                row["group"] = json!(s.groups[id]);
                row["suppressed"] = json!(u.reaction.prone());
                row["cover"] = json!(id < 8 && s.squad.covered & (1 << id) != 0);
                row["disabled"] = json!({"engine":u.engine,"crew":u.crew,"tracks":u.tracks,"gun":u.systems.weapon_disabled()});
                row["wounded"] = json!(u.aid.down());
                row["smoke"] = json!(id < 8 && f.grenades() & (1 << id) != 0);
                row["ammo"] = if id == 8 {
                    json!(u.systems.stores.ammo)
                } else {
                    json!(s.logistics.rounds[id])
                };
                if id == 8 {
                    row["fuel"] = json!(u.systems.stores.fuel);
                }
            }
            units.push(row);
        }
        let sites: Vec<_> = CENTRES
            .into_iter()
            .zip(s.objectives.points)
            .map(|(at, p)| {
                let mut site = json!({"at":at,"owner":p.owner});
                if f.visible([at[0], 0, at[1]]) {
                    site["progress"] = json!(p.progress);
                    site["contested"] = json!(p.contested);
                }
                site
            })
            .collect();
        let n = &s.logistics.sides[0];
        let facilities: Vec<_> = n
            .sites
            .iter()
            .map(|v| json!({"point":v.point,"active":v.active}))
            .collect();
        // Publish nonzero runs. The client replaces the previous grid on every observation.
        let mut runs = Vec::new();
        let mut base = 0;
        for r in f.cells().chunk_by(|a, b| a == b) {
            if r[0] != 0 {
                runs.push([base, r.len(), usize::from(r[0])]);
            }
            base += r.len();
        }
        let mut bearings: Vec<_> = s.intel[9..]
            .iter()
            .filter(|v| v.state == voxel_sim::detection::Detection::Suspicious && v.bearing < 8)
            .map(|v| v.bearing)
            .collect();
        bearings.sort_unstable();
        bearings.dedup();
        json!({"tick":s.tick,"team":0,"difficulty":s.difficulty,"bearings":bearings,"population":voxel_sim::battle::reserve::population(&s.units,0),"changed_bricks":f.publications(),"started":s.started.is_some(),"paused":s.paused,"elapsed":s.elapsed_ticks,
           "units":units,"points":sites,"balance":s.objectives.balance(0),
           "logistics":{"sites":facilities,"auto":n.auto,"cargo":n.cargo,"supply":n.supply,
              "truck":{"point":n.truck.point,"active":n.truck.active},
              "carrier":{"point":n.carrier.point,"active":n.carrier.active},"patient":n.patient,"medic":n.medic},
           "fog":runs,"clouds":f.clouds(),"flashes":f.flashes(),"outcome":s.objectives.outcome.map(|o|format!("{o:?}"))})
    }
    fn step(&mut self, orders: &[Order]) -> Result<(), (i32, &'static str)> {
        let s = self.battle.snapshot();
        if s.objectives.outcome.is_some() {
            return Err((-32001, "Match ended"));
        }
        if s.tick >= 324000 {
            return Err((-32002, "Session limit"));
        }
        let mut deployed = s.started.is_some();
        for cmd in orders {
            if matches!(cmd, Order::Difficulty { .. }) && deployed {
                return Err(INVALID);
            }
            deployed |= matches!(cmd, Order::Begin);
            if let Order::Attack { target, .. } = *cmd
                && (target >= s.units.len() || !s.visible(target))
            {
                return Err(INVALID);
            }
        }
        let tick = s.tick + 1;
        let batch: Vec<_> = orders
            .iter()
            .map(|&cmd| TickCommand { tick, cmd })
            .collect();
        self.battle
            .step_fixed_30hz(tick, &batch, &mut self.damage)
            .map_err(|_| INVALID)?;
        if let Some(tx) = &self.stream {
            tx.append(self.frame(tick, orders));
        }
        Ok(())
    }
    fn frame(&self, tick: u64, orders: &[Order]) -> Value {
        json!({"tick":tick,"orders":orders,"ended":self.battle.snapshot().objectives.outcome.is_some() || tick>=324000,"opening":self.opening,"digest":format!("{:016x}",self.battle.state_hash(&self.damage))})
    }
    fn call(&mut self, method: &str, params: Value) -> Rpc {
        let obj = params.as_object().ok_or(INVALID)?;
        match method {
            "observe" if obj.is_empty() => Ok(self.observe()),
            "terrain" if obj.len() == 1 => {
                let pts: Vec<[u32; 3]> =
                    serde_json::from_value(params["points"].clone()).map_err(|_| INVALID)?;
                if pts.len() > 256 {
                    return Err(INVALID);
                }
                Ok(json!(
                    pts.into_iter()
                        .map(|p| self.battle.observed_material(0, p, self.damage.storage()))
                        .collect::<Vec<_>>()
                ))
            }
            "step" => {
                if obj
                    .keys()
                    .any(|k| !matches!(k.as_str(), "orders" | "ticks" | "after" | "realtime"))
                {
                    return Err(INVALID);
                }
                let now = self.battle.snapshot().tick;
                if obj.get("after").is_some_and(|a| a.as_u64() != Some(now)) {
                    return Err((-32003, "Stale tick"));
                }
                let count = obj
                    .get("ticks")
                    .map_or(Some(1), Value::as_u64)
                    .filter(|n| (1..=120).contains(n))
                    .ok_or(INVALID)?;
                let orders: Vec<Order> =
                    serde_json::from_value(obj.get("orders").cloned().unwrap_or_else(|| json!([])))
                        .map_err(|_| INVALID)?;
                let realtime = obj
                    .get("realtime")
                    .map_or(Some(false), Value::as_bool)
                    .ok_or(INVALID)?;
                let started = Instant::now();
                self.step(&orders)?;
                for i in 1..count {
                    if self.battle.snapshot().objectives.outcome.is_some()
                        || self.battle.snapshot().tick >= 324000
                    {
                        break;
                    }
                    if realtime {
                        thread::sleep(
                            Duration::from_secs_f64(i as f64 / 30.)
                                .saturating_sub(started.elapsed()),
                        );
                    }
                    self.step(&[])?;
                }
                Ok(self.observe())
            }
            "observe" | "terrain" => Err(INVALID),
            _ => Err((-32601, "Method not found")),
        }
    }
}

fn error(id: Value, (code, message): (i32, &str)) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn request(line: &[u8], dispatch: impl FnOnce(&str, Value) -> Rpc) -> Option<Value> {
    let Ok(mut msg) = serde_json::from_slice::<Value>(line) else {
        return Some(error(Value::Null, (-32700, "Parse error")));
    };
    let invalid = || Some(error(Value::Null, (-32600, "Invalid Request")));
    if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return invalid();
    }
    let id = msg.get("id").cloned();
    if id
        .as_ref()
        .is_some_and(|v| !v.is_null() && !v.is_number() && !v.is_string())
    {
        return invalid();
    }
    let params = msg
        .as_object_mut()?
        .remove("params")
        .unwrap_or_else(|| json!({}));
    let out = dispatch(msg["method"].as_str()?, params);
    let id = id?;
    Some(match out {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(e) => error(id, e),
    })
}

fn serve(host: &mut Host, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = Read::by_ref(&mut input)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 > MAX_LINE {
            writeln!(output, "{}", error(Value::Null, (-32600, "Line too long")))?;
            return output.flush();
        }
        if let Some(answer) = request(&line, |m, p| host.call(m, p)) {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(2);
    let root = args.next().ok_or("expected assets directory")?;
    let file = args.next().ok_or("expected map path")?;
    let mut workers = 8usize;
    let mut opening = String::from("central");
    let mut agent = None;
    let mut observer = None;
    let mut demo = false;
    while let Some(k) = args.next() {
        let mut val = || {
            args.next()
                .and_then(|v| v.into_string().ok())
                .ok_or("missing option value")
        };
        match k.to_str() {
            Some("--opening") => opening = val()?,
            Some("--workers") => workers = val()?.parse()?,
            Some("--demo") => demo = true,
            Some("--agent-port") => agent = Some(val()?.parse::<u16>()?),
            Some("--spectator-port") => observer = Some(val()?.parse::<u16>()?),
            _ => return Err("unknown bridge option".into()),
        }
    }
    if demo && (agent.is_some() || observer.is_none()) {
        return Err("--demo requires only a spectator port".into());
    }
    let listen = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let agent = agent.map(listen).transpose()?;
    let observer = observer.map(listen).transpose()?;
    let assets = Arc::new(load_set(Path::new(&root), &[])?);
    let map = Map::decode(&std::fs::read(file)?, &assets, workers)?;
    let mut damage = Demolition::new(&map, BrickMap::build(&map)?, 4096, assets.clone(), 0x3401)?;
    damage.enable_structures(&map, false);
    let initial = Battle::staged(&map, &damage, assets);
    let battle = match opening.as_str() {
        "approach" => initial.approach(damage.storage()),
        "central" => initial.combined_arms(false),
        "last" => initial.combined_arms(true),
        _ => return Err("invalid opening".into()),
    };
    let mut host = Host {
        battle,
        damage,
        opening,
        stream: None,
    };
    if let Some(socket) = observer {
        if demo {
            let (mut conn, _) = socket.accept()?;
            let start = Instant::now();
            for tick in 1..=120 {
                let orders = match tick {
                    1 => vec![Order::Begin],
                    15 => vec![Order::Move {
                        mask: 7,
                        at: [3980.257123456789, 4000.125],
                    }],
                    _ => vec![],
                };
                host.step(&orders).map_err(|(_, msg)| msg)?;
                writeln!(conn, "{}", host.frame(tick, &orders))?;
                thread::sleep(
                    Duration::from_secs_f64(tick as f64 / 30.).saturating_sub(start.elapsed()),
                );
                if host.battle.snapshot().objectives.outcome.is_some() {
                    break;
                }
            }
            return Ok(());
        }
        let stream = Arc::new(Stream::default());
        host.stream = Some(stream.clone());
        thread::spawn(move || {
            for sink in socket.incoming().flatten() {
                let _ = sink.set_write_timeout(Some(Duration::from_secs(5)));
                if Arc::strong_count(&stream) < 10 {
                    let mirror = stream.clone();
                    thread::spawn(move || {
                        let _ = mirror.follow(sink);
                    });
                }
            }
        });
    }
    if let Some(socket) = agent {
        for peer in socket.incoming() {
            let peer = peer?;
            peer.set_nodelay(true)?;
            if let Err(err) = serve(&mut host, BufReader::new(&peer), &peer) {
                eprintln!("agent disconnected: {err}");
            }
        }
    } else {
        serve(&mut host, io::stdin().lock(), io::stdout().lock())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn envelopes_are_single_requests_and_notifications_have_no_reply() {
        for bad in [
            b"[".as_slice(),
            b"{}",
            br#"{"id":[],"jsonrpc":"2.0","method":"step"}"#,
        ] {
            assert!(request(bad, |_, _| panic!()).unwrap()["error"].is_object());
        }
        let mut called = false;
        assert!(
            request(br#"{"jsonrpc":"2.0","method":"step"}"#, |_, _| {
                called = true;
                Ok(Value::Null)
            })
            .is_none()
        );
        assert!(called);
        let msg = request(
            br#"{"id":"abc","jsonrpc":"2.0","method":"step"}"#,
            |_, _| Err(INVALID),
        )
        .unwrap();
        assert_eq!(msg["id"], "abc");
        assert_eq!(msg["error"]["code"], -32602);
    }
}
