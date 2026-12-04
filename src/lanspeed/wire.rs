//! What the two ends say to each other: a hello line asking for a test, the server's answer,
//! the lines a receiver reports each interval, and the UDP datagrams. Lines are `word key=value
//! ...`, so either end can be read by eye with a packet capture.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Bumped when a line or datagram changes shape, so an older copy is refused rather than misread.
pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        }
    }
}

/// Which way the data goes, from the client's point of view: upload sends to the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Upload,
    Download,
}

impl Direction {
    pub fn name(self) -> &'static str {
        match self {
            Direction::Upload => "upload",
            Direction::Download => "download",
        }
    }
}

/// One transfer, one way, as the client asks for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Test {
    pub protocol: Protocol,
    pub direction: Direction,
    /// Connections (or UDP sockets) sending at once.
    pub streams: usize,
    pub seconds: Duration,
    /// How often the receiver reports what arrived.
    pub interval: Duration,
    /// UDP only: how fast to send, in Mbps; 0 is as fast as the sender can.
    pub mbps: f32,
}

impl Test {
    /// `hello version=1 protocol=tcp direction=upload streams=1 seconds=10 interval_ms=1000 mbps=10`
    pub fn hello(&self) -> String {
        format!(
            "hello version={VERSION} protocol={} direction={} streams={} seconds={} \
             interval_ms={} mbps={}",
            self.protocol.name(),
            self.direction.name(),
            self.streams,
            self.seconds.as_secs_f32(),
            self.interval.as_millis(),
            self.mbps
        )
    }

    pub fn from_hello(line: &str) -> Result<Test, String> {
        let (word, fields) = fields(line);
        if word != "hello" {
            return Err(format!("expected a hello, got {word:?}"));
        }
        let field =
            |key: &str| field(&fields, key).ok_or_else(|| format!("the hello has no {key}"));
        let version: u32 = parse(field("version")?)?;
        if version != VERSION {
            return Err(format!(
                "the other end speaks version {version}, this one {VERSION}: update one of them"
            ));
        }
        let protocol = match field("protocol")? {
            "tcp" => Protocol::Tcp,
            "udp" => Protocol::Udp,
            other => return Err(format!("unknown protocol {other}")),
        };
        let direction = match field("direction")? {
            "upload" => Direction::Upload,
            "download" => Direction::Download,
            other => return Err(format!("unknown direction {other}")),
        };
        let seconds: f32 = parse(field("seconds")?)?;
        if !seconds.is_finite() || !(0.1..=3600.0).contains(&seconds) {
            return Err("seconds must be 0.1 to 3600".to_string());
        }
        let interval_ms: u64 = parse(field("interval_ms")?)?;
        if interval_ms > 3_600_000 {
            return Err("interval_ms must be 3600000 or less".to_string());
        }
        let mbps: f32 = parse(field("mbps")?)?;
        if !mbps.is_finite() || mbps < 0.0 {
            return Err("mbps must be 0 or more".to_string());
        }
        let test = Test {
            protocol,
            direction,
            streams: parse(field("streams")?)?,
            seconds: Duration::from_secs_f32(seconds),
            interval: Duration::from_millis(interval_ms.max(100)),
            mbps,
        };
        if test.streams == 0 || test.streams > 64 {
            return Err("streams must be 1 to 64".to_string());
        }
        Ok(test)
    }
}

/// What a receiver counted over one interval, or over the whole transfer.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// Seconds since the transfer began, at the interval's start and end.
    pub from: f32,
    pub to: f32,
    pub bytes: u64,
    /// UDP only: the datagrams that arrived, the ones that didn't, and the jitter.
    pub datagrams: Option<Datagrams>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Datagrams {
    pub got: u64,
    pub lost: u64,
    /// How much one datagram's transit differed from the one before, smoothed, in ms.
    pub jitter_ms: f32,
}

impl Report {
    pub fn mbps(&self) -> f32 {
        let seconds = (self.to - self.from) as f64;
        if seconds <= 0.0 {
            return 0.0;
        }
        (self.bytes as f64 * 8.0 / seconds / 1e6) as f32
    }

    /// The share of datagrams lost, as a percentage; None for TCP.
    pub fn loss(&self) -> Option<f32> {
        let datagrams = self.datagrams?;
        Some(match datagrams.got + datagrams.lost {
            0 => 0.0,
            sent => datagrams.lost as f32 * 100.0 / sent as f32,
        })
    }

    /// `interval from=0.000 to=1.000 bytes=117000000` (`total` for the whole transfer), with
    /// `got`, `lost` and `jitter_us` after for UDP.
    pub fn line(&self, total: bool) -> String {
        let mut line = format!(
            "{} from={:.3} to={:.3} bytes={}",
            if total { "total" } else { "interval" },
            self.from,
            self.to,
            self.bytes
        );
        if let Some(datagrams) = self.datagrams {
            line.push_str(&format!(
                " got={} lost={} jitter_us={}",
                datagrams.got,
                datagrams.lost,
                (datagrams.jitter_ms * 1000.0).round() as u64
            ));
        }
        line
    }

    /// Reads a report line back: the report, and whether it was the total.
    pub fn from_line(line: &str) -> Result<(Report, bool), String> {
        let (word, fields) = fields(line);
        let total = match word {
            "interval" => false,
            "total" => true,
            other => return Err(format!("expected a report, got {other:?}")),
        };
        let field =
            |key: &str| field(&fields, key).ok_or_else(|| format!("the report has no {key}"));
        let datagrams = match field("got") {
            Ok(got) => {
                let jitter_us: u64 = parse(field("jitter_us")?)?;
                Some(Datagrams {
                    got: parse(got)?,
                    lost: parse(field("lost")?)?,
                    jitter_ms: jitter_us as f32 / 1000.0,
                })
            }
            Err(_) => None,
        };
        let from: f32 = parse(field("from")?)?;
        let to: f32 = parse(field("to")?)?;
        if !from.is_finite() || !to.is_finite() || from < 0.0 || to < from {
            return Err("the report has an invalid interval".to_string());
        }
        let report = Report {
            from,
            to,
            bytes: parse(field("bytes")?)?,
            datagrams,
        };
        Ok((report, total))
    }
}

/// The first word of a line and its `key=value` pairs.
pub fn fields(line: &str) -> (&str, Vec<(&str, &str)>) {
    let mut words = line.split_whitespace();
    let word = words.next().unwrap_or_default();
    let fields = words.filter_map(|pair| pair.split_once('=')).collect();
    (word, fields)
}

/// The value for `key` in a parsed line's `key=value` pairs.
pub fn field<'a>(fields: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, value)| *value)
}

fn parse<T: std::str::FromStr>(value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("can't read {value:?} in a line from the other end"))
}

/// The server's answers to a hello: a token the data connections name, or why not.
pub const OK: &str = "ok";
pub const BUSY: &str = "busy";
pub const REFUSED: &str = "refused";
/// What a data connection (or a UDP socket's first datagram) says: `data token=...`.
pub const DATA: &str = "data";
/// The server's last word on a control connection.
pub const DONE: &str = "done";

/// A UDP datagram: one byte saying what it is, then for data the stream's sequence number and
/// when it was sent (nanoseconds since the sender began), then padding to `DATAGRAM` bytes.
pub const DATAGRAM: usize = 1400;
const HELLO: u8 = 1;
const PACKET: u8 = 2;
const FIN: u8 = 3;

pub enum Datagram<'a> {
    /// Where a stream comes from, by its token: the server sends to the address this came from.
    Hello(&'a str),
    Packet {
        seq: u32,
        sent_ns: u64,
    },
    /// The stream is over; sent a few times, since UDP can lose it.
    Fin,
}

impl Datagram<'_> {
    /// Writes a data packet header into a reusable `DATAGRAM`-byte buffer without allocating.
    pub fn write_packet(buffer: &mut [u8; DATAGRAM], seq: u32, sent_ns: u64) {
        buffer[0] = PACKET;
        buffer[1..5].copy_from_slice(&seq.to_be_bytes());
        buffer[5..13].copy_from_slice(&sent_ns.to_be_bytes());
    }

    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Datagram::Hello(token) => {
                let mut bytes = vec![HELLO];
                bytes.extend_from_slice(token.as_bytes());
                bytes
            }
            Datagram::Packet { seq, sent_ns } => {
                let mut bytes = [0u8; DATAGRAM];
                Datagram::write_packet(&mut bytes, *seq, *sent_ns);
                bytes.to_vec()
            }
            Datagram::Fin => vec![FIN],
        }
    }

    pub fn read(bytes: &[u8]) -> Option<Datagram<'_>> {
        match *bytes.first()? {
            HELLO => Some(Datagram::Hello(std::str::from_utf8(&bytes[1..]).ok()?)),
            PACKET if bytes.len() >= 13 => Some(Datagram::Packet {
                seq: u32::from_be_bytes(bytes[1..5].try_into().ok()?),
                sent_ns: u64::from_be_bytes(bytes[5..13].try_into().ok()?),
            }),
            FIN => Some(Datagram::Fin),
            _ => None,
        }
    }
}

/// Which stream a datagram belongs to: the socket it came in on and where it came from. The
/// server hears every stream on one socket, from a different port each; the client hears one
/// stream a socket.
pub type Stream = (usize, SocketAddr);

/// A control connection, read a line at a time. Both ends use it.
pub struct Lines {
    reader: BufReader<TcpStream>,
}

impl Lines {
    pub fn new(stream: TcpStream) -> Lines {
        Lines {
            reader: BufReader::new(stream),
        }
    }

    pub fn say(&mut self, line: &str) -> Result<(), String> {
        self.reader
            .get_mut()
            .write_all(format!("{line}\n").as_bytes())
            .map_err(|e| format!("the other end went away: {e}"))
    }

    /// The next line, without its newline.
    pub fn hear(&mut self) -> Result<String, String> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Err("the other end hung up".to_string()),
            Ok(_) => Ok(line.trim_end().to_string()),
            Err(e) => Err(format!("the other end went quiet: {e}")),
        }
    }

    /// Hears the receiver's reports until `done`, handing each interval on and keeping the
    /// total. Polls with a short timeout so a failed sender can wake and stop it without hanging.
    pub fn reports(
        &mut self,
        abort: &AtomicBool,
        mut each: impl FnMut(&Report),
    ) -> Result<Option<Report>, String> {
        self.reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| e.to_string())?;
        let mut total = None;
        loop {
            if abort.load(Ordering::Relaxed) {
                return Ok(total);
            }
            let mut line = String::new();
            let line = match self.reader.read_line(&mut line) {
                Ok(0) => return Err("the other end hung up".to_string()),
                Ok(_) => line.trim_end().to_string(),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(format!("the other end went quiet: {error}")),
            };
            if line == DONE {
                return Ok(total);
            }
            if line.starts_with(REFUSED) {
                return Err(format!("the server gave up: {line}"));
            }
            let (report, is_total) = Report::from_line(&line)?;
            match is_total {
                true => total = Some(report),
                false => each(&report),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test() -> Test {
        Test {
            protocol: Protocol::Udp,
            direction: Direction::Download,
            streams: 4,
            seconds: Duration::from_secs(10),
            interval: Duration::from_millis(500),
            mbps: 100.0,
        }
    }

    #[test]
    fn a_hello_reads_back_as_the_test_asked_for() {
        let line = test().hello();
        assert_eq!(
            line,
            "hello version=1 protocol=udp direction=download streams=4 seconds=10 \
             interval_ms=500 mbps=100"
        );
        assert_eq!(Test::from_hello(&line), Ok(test()));
        assert!(Test::from_hello("data token=1").is_err());
        assert!(Test::from_hello("hello version=9 protocol=tcp").is_err());
        assert!(Test::from_hello(&test().hello().replace("streams=4", "streams=0")).is_err());
        assert!(Test::from_hello(&test().hello().replace("seconds=10", "seconds=inf")).is_err());
        assert!(Test::from_hello(&test().hello().replace("seconds=10", "seconds=1e30")).is_err());
        assert!(Test::from_hello(&test().hello().replace("mbps=100", "mbps=-5")).is_err());
        assert!(Report::from_line("interval from=NaN to=1.0 bytes=0").is_err());
    }

    #[test]
    fn a_report_reads_back_with_or_without_datagrams() {
        let tcp = Report {
            from: 0.0,
            to: 1.0,
            bytes: 117_000_000,
            datagrams: None,
        };
        assert_eq!(
            tcp.line(false),
            "interval from=0.000 to=1.000 bytes=117000000"
        );
        assert_eq!(
            Report::from_line(&tcp.line(false)),
            Ok((tcp.clone(), false))
        );
        assert_eq!(tcp.mbps(), 936.0);
        assert_eq!(tcp.loss(), None);
        let udp = Report {
            from: 1.0,
            to: 2.0,
            bytes: 1_400_000,
            datagrams: Some(Datagrams {
                got: 990,
                lost: 10,
                jitter_ms: 0.25,
            }),
        };
        assert_eq!(
            udp.line(true),
            "total from=1.000 to=2.000 bytes=1400000 got=990 lost=10 jitter_us=250"
        );
        assert_eq!(Report::from_line(&udp.line(true)), Ok((udp.clone(), true)));
        assert_eq!(udp.loss(), Some(1.0));
        assert!(Report::from_line("done").is_err());
    }

    #[test]
    fn datagrams_read_back() {
        let packet = Datagram::Packet {
            seq: 7,
            sent_ns: 1_500_000,
        };
        let bytes = packet.bytes();
        assert_eq!(bytes.len(), DATAGRAM);
        assert!(matches!(
            Datagram::read(&bytes),
            Some(Datagram::Packet {
                seq: 7,
                sent_ns: 1_500_000
            })
        ));
        assert!(matches!(
            Datagram::read(&Datagram::Hello("abc").bytes()),
            Some(Datagram::Hello("abc"))
        ));
        assert!(matches!(
            Datagram::read(&Datagram::Fin.bytes()),
            Some(Datagram::Fin)
        ));
        assert!(Datagram::read(&[]).is_none());
        assert!(Datagram::read(&[PACKET, 1, 2]).is_none());
    }
}
