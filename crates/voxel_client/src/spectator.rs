//! A localhost-only, read-only mirror. Network delays pause the replica, never the renderer.
use super::{Options, demolition::Opening};
use std::{
    io::{ErrorKind, Read},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use voxel_shared::protocol::TickCommand;
use voxel_sim::battle::Order;

#[derive(Clone, Copy)]
pub enum Mode {
    Watch(u16),
    Host(u16),
    Demo,
}
struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct Feed {
    stream: TcpStream,
    _host: Option<Host>,
    data: Vec<u8>,
    opening: &'static str,
    next: u64,
    pub status: Status,
}
#[derive(Clone, Default)]
pub struct Status {
    pub tick: u64,
    pub ended: bool,
    pub log: std::collections::VecDeque<String>,
    pub selected: u128,
    pub digest: u64,
}
impl Status {
    pub fn paint(&self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        if screen.width() < 950. {
            return;
        }
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("agent-log"),
        ));
        let r = egui::Rect::from_min_size(
            egui::pos2(screen.center().x - 180., screen.bottom() - 214.),
            egui::vec2(360., 68.),
        );
        p.rect_filled(r, 5, egui::Color32::from_black_alpha(202));
        let state = if self.ended { "END" } else { "LIVE" };
        let header = format!(
            "AGENT   {state}    #{:06}    {:016x}",
            self.tick, self.digest
        );
        for (i, t) in std::iter::once(&header)
            .chain(self.log.iter().rev())
            .take(3)
            .enumerate()
        {
            p.text(
                r.min + egui::vec2(10., 12. + 20. * i as f32),
                egui::Align2::LEFT_CENTER,
                t,
                egui::FontId::monospace(12.),
                if i == 0 {
                    egui::Color32::LIGHT_GREEN
                } else {
                    egui::Color32::WHITE
                },
            );
        }
    }
}
fn open_name(o: Opening) -> &'static str {
    match o {
        Opening::Approach => "approach",
        Opening::LastWave => "last",
        _ => "central",
    }
}
impl Feed {
    pub fn connect(mode: Mode, o: &Options, path: &Path) -> Result<Self, String> {
        let mut host = None;
        let port = if let Mode::Watch(p) = mode {
            p
        } else {
            let temp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
            let port = temp.local_addr().map_err(|e| e.to_string())?.port();
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name("voxel_cli.exe");
            let mut cmd = Command::new(exe);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            cmd.arg("--bridge")
                .arg(&o.assets)
                .arg(path)
                .arg("--workers")
                .arg(o.workers.to_string())
                .arg("--opening")
                .arg(open_name(o.opening))
                .arg("--spectator-port")
                .arg(port.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            if let Mode::Host(agent) = mode {
                if agent == port {
                    return Err("agent port is in use".into());
                }
                cmd.arg("--agent-port").arg(agent.to_string());
            } else {
                cmd.arg("--demo");
            }
            drop(temp);
            host = Some(Host(cmd.spawn().map_err(|e| format!("voxel_cli: {e}"))?));
            port
        };
        let start = Instant::now();
        let stream = loop {
            if let Some(h) = host.as_mut()
                && h.0.try_wait().map_err(|e| e.to_string())?.is_some()
            {
                return Err("CLI exited before connection".into());
            }
            match TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
                Ok(s) => break s,
                Err(e) if start.elapsed() > Duration::from_secs(15) => return Err(e.to_string()),
                Err(_) => std::thread::sleep(Duration::from_millis(75)),
            }
        };
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Self {
            stream,
            _host: host,
            data: Vec::new(),
            opening: open_name(o.opening),
            next: 1,
            status: Status::default(),
        })
    }
    pub fn take(&mut self, out: &mut Vec<TickCommand<Order>>) -> Result<bool, &'static str> {
        if self.status.ended {
            return Ok(false);
        }
        loop {
            if let Some(n) = self.data.iter().position(|&b| b == b'\n') {
                if n > 65536 {
                    return Err("watch frame too long");
                }
                let line: serde_json::Value =
                    serde_json::from_slice(&self.data[..n]).map_err(|_| "bad watch packet")?;
                self.data.drain(..=n);
                if line["tick"].as_u64() != Some(self.next)
                    || line["opening"].as_str() != Some(self.opening)
                {
                    return Err("unexpected spectator tick or opening");
                }
                let digest =
                    u64::from_str_radix(line["digest"].as_str().ok_or("missing digest")?, 16)
                        .map_err(|_| "bad digest")?;
                let orders = line["orders"].as_array().ok_or("orders missing")?;
                if orders.len() > 32 {
                    return Err("too many orders");
                }
                out.clear();
                for v in orders {
                    let cmd: Order =
                        serde_json::from_value(v.clone()).map_err(|_| "bad spectator order")?;
                    let name = v
                        .as_str()
                        .or_else(|| v.as_object()?.keys().next().map(String::as_str))
                        .unwrap_or("order");
                    let mask = v[name]["mask"].as_u64().unwrap_or(0) as u128
                        & ((1 << voxel_sim::battle::RED) - 1);
                    if mask != 0 {
                        self.status.selected = mask;
                    }
                    let extra = v[name]
                        .get("target")
                        .map(|t| format!(" -> {t}"))
                        .unwrap_or_default();
                    self.status
                        .log
                        .push_back(format!("#{}  {name}  [{mask:03x}]{extra}", self.next));
                    if self.status.log.len() > 8 {
                        self.status.log.pop_front();
                    }
                    out.push(TickCommand {
                        tick: self.next,
                        cmd,
                    });
                }
                self.status.ended = line["ended"].as_bool().unwrap_or(false);
                self.status.tick = self.next;
                self.status.digest = digest;
                self.next += 1;
                return Ok(true);
            }
            if self.data.len() > 65536 {
                return Err("watch frame too long");
            }
            let mut buf = [0u8; 8192];
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    if !self.data.is_empty() {
                        return Err("truncated spectator frame");
                    }
                    self.status.ended = true;
                    return Ok(false);
                }
                Ok(n) => self.data.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
                Err(_) => return Err("spectator connection failed"),
            }
        }
    }
}
