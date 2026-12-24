use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{Write, stderr, stdout},
};

use colored::Colorize;
use derive_new::new;
use lazy_static::lazy_static;

#[derive(PartialEq, Eq, Clone, Copy, derive_more::Display, Hash)]
pub enum TunnelOutputKind {
    Error,
    UserInfo,
    Warning,
    Log,
    Debug,
}
#[derive(Debug, Clone, Copy)]
pub struct Pin(u16);

pub trait Tunnel {
    fn writeln(&self, t: &str);
    fn ewriteln(&self, t: &str);
    fn write_high(&self, kind: TunnelOutputKind, t: &str);
    fn error(&self, t: &str) {
        self.write_high(TunnelOutputKind::Error, t)
    }
    fn log(&self, t: &str) {
        self.write_high(TunnelOutputKind::Log, t);
    }
    fn user_info(&self, t: &str) {
        self.write_high(TunnelOutputKind::UserInfo, t);
    }
    fn warning(&self, t: &str) {
        self.write_high(TunnelOutputKind::Warning, t);
    }
}

lazy_static! {
    static ref COLOR_MAP: HashMap<TunnelOutputKind, colored::Color> = HashMap::from_iter([
        (TunnelOutputKind::Debug, colored::Color::Green),
        (TunnelOutputKind::Error, colored::Color::Red),
        (TunnelOutputKind::UserInfo, colored::Color::White),
        (TunnelOutputKind::Warning, colored::Color::Yellow),
        (TunnelOutputKind::Log, colored::Color::BrightBlue)
    ],);
    static ref NAME_MAP: HashMap<TunnelOutputKind, &'static str> = HashMap::from_iter([
        (TunnelOutputKind::Debug, "DEBUG: "),
        (TunnelOutputKind::Error, "ERROR: "),
        (TunnelOutputKind::UserInfo, ""),
        (TunnelOutputKind::Warning, "WARNING: "),
        (TunnelOutputKind::Log, "LOG: ")
    ],);
}

#[derive(Default, Clone, derive_new::new)]
pub struct StdTunnel {
    pub logs: HashSet<TunnelOutputKind>,
    pub color: bool,
    pub flush: bool,
}
impl StdTunnel {
    fn flush_if_should(&self, what: &mut impl Write) {
        if self.flush {
            stdout().flush();
        }
    }
}

impl Tunnel for StdTunnel {
    fn write_high(&self, kind: TunnelOutputKind, t: &str) {
        if self.logs.contains(&kind) {
            if self.color {
                eprint!("{}{t}\n", NAME_MAP[&kind].color(COLOR_MAP[&kind]))
            } else {
                eprint!("{}{t}\n", NAME_MAP[&kind])
            }
        }
        self.flush_if_should(&mut stderr());
    }

    fn writeln(&self, t: &str) {
        print!("{t}\n");
        self.flush_if_should(&mut stdout());
    }

    fn ewriteln(&self, t: &str) {
        eprint!("{t}\n");
        self.flush_if_should(&mut stderr());
    }
}
