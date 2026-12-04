//! Entry point: reads the command line, picks the feature, and opens its screen (or prints its
//! table when asked for plain output, or writes its report).

mod brand;
mod calc;
mod dhcp;
mod dns;
mod lanspeed;
mod os;
mod ping;
mod report;
mod scan;
mod sonos;
mod speedtest;
mod ui;
mod update;
mod wake;
mod wanip;
mod wifi;

use anyhow::bail;
use clap::{Parser, Subcommand};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

/// Looks at the network around this machine. `<mode> --help` shows its options.
// Each mode is a clap subcommand, so `ping --help` has a page of its own. Keep every help line
// within 80 columns (clap doesn't wrap them): a mode's summary to 66 characters, an option's to
// what its column leaves.
#[derive(Parser)]
#[command(name = brand::BIN, version, about, arg_required_else_help = true)]
#[command(
    disable_help_subcommand = true,
    subcommand_help_heading = "Modes",
    subcommand_value_name = "MODE"
)]
#[command(styles = ui::theme::HELP)]
struct Args {
    #[command(subcommand)]
    mode: Mode,
    /// Print a table and exit, no screen.
    #[arg(long, global = true)]
    plain: bool,
    /// Write a PDF report to FILE and exit.
    #[arg(long, value_name = "FILE", global = true, conflicts_with = "plain")]
    report: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Mode {
    /// Sweep a subnet: each host's address, MAC, maker and name.
    Sweep {
        /// Like 192.168.1.0/24. The one this machine is on by default.
        subnet: Option<String>,
        /// Hosts matching an address, range, MAC, maker or name.
        #[arg(long, alias = "find", value_name = "TERMS")]
        filter: Vec<String>,
    },
    /// The WiFi networks heard here and how their channels overlap.
    Wireless {
        /// With --report: seconds to scan first.
        #[arg(long, value_name = "SECONDS", default_value_t = 10)]
        scan_for: u64,
    },
    /// Download, upload, latency and jitter against Cloudflare.
    #[command(alias = "speedtest")]
    Speed {
        /// How many times to run it.
        #[arg(long, value_name = "N", default_value_t = 1)]
        count: u32,
        /// Seconds between runs.
        #[arg(long, value_name = "SECONDS", default_value_t = 5)]
        wait: u64,
    },
    /// Ping up to five hosts over and over: round trips and loss.
    Ping {
        /// Up to five names or IPv4 addresses. The gateway, Cloudflare (1.1.1.1) and Google
        /// (8.8.8.8) by default.
        #[arg(value_name = "HOST", num_args = 0..=5)]
        hosts: Vec<String>,
        /// How many pings. 0 (the default) until you quit.
        #[arg(long, value_name = "N")]
        count: Option<u32>,
        /// Milliseconds between pings.
        #[arg(long, value_name = "MS", default_value_t = 500)]
        wait: u64,
    },
    /// Trace the route to a host, round after round: where loss starts.
    Trace {
        /// The name or IPv4 address to trace.
        host: String,
        /// How many rounds. 0 (the default) until you quit.
        #[arg(long, value_name = "N")]
        count: Option<u32>,
        /// Milliseconds between a hop's echoes.
        #[arg(long, value_name = "MS", default_value_t = 1000)]
        wait: u64,
    },
    /// Throughput between two machines on the LAN, iperf-style.
    Lanspeed {
        /// Serve tests for clients until you quit.
        #[arg(long, conflicts_with = "connect", required_unless_present = "connect")]
        serve: bool,
        /// Test against a machine running --serve.
        #[arg(long, value_name = "HOST")]
        connect: Option<String>,
        /// The port to serve or connect to.
        #[arg(long, value_name = "PORT", default_value_t = lanspeed::PORT)]
        port: u16,
        /// Test over TCP (the default).
        #[arg(long, conflicts_with = "udp")]
        tcp: bool,
        /// Test over UDP: loss and jitter too.
        #[arg(long)]
        udp: bool,
        /// Only send to the server.
        #[arg(long, conflicts_with = "download")]
        upload: bool,
        /// Only receive from the server.
        #[arg(long)]
        download: bool,
        /// Seconds each transfer runs.
        #[arg(long, value_name = "SECONDS", default_value_t = 10.0)]
        time: f32,
        /// Connections at once, 1 to 64.
        #[arg(long, value_name = "N", default_value_t = 1)]
        streams: usize,
        /// Seconds between rows.
        #[arg(long, value_name = "SECONDS", default_value_t = 1.0)]
        interval: f32,
        /// UDP send rate, all streams. 0 floods.
        #[arg(long, value_name = "MBPS", default_value_t = 10.0)]
        bitrate: f32,
        /// How many times to run it.
        #[arg(long, value_name = "N", default_value_t = 1)]
        count: u32,
        /// Seconds between runs.
        #[arg(long, value_name = "SECONDS", default_value_t = 5)]
        wait: u64,
    },
    /// Look up a name's DNS records, timed, authoritative or not.
    Dns {
        /// A name like example.com, or an address for its name.
        name: String,
        /// Record types like a, aaaa, mx, txt or any. A by default.
        #[arg(long = "type", value_name = "TYPE", value_delimiter = ',')]
        types: Vec<String>,
        /// Name servers to ask. The system's by default.
        #[arg(long, value_name = "SERVER", value_delimiter = ',')]
        server: Vec<String>,
        /// Ask the domain's own name server, past any cache.
        #[arg(long)]
        authoritative: bool,
        /// Ask over TCP instead of UDP.
        #[arg(long)]
        tcp: bool,
        /// Also ask whois who registered it.
        #[arg(long)]
        whois: bool,
    },
    /// Work out a subnet: network, broadcast, usable range and masks.
    #[command(alias = "calc")]
    Cidr {
        /// Like 10.0.4.0/22, 192.168.1.0/255.255.252.0 or 2001:db8::/48.
        subnet: String,
        /// The mask, if not after a slash, like 255.255.252.0.
        mask: Option<String>,
    },
    /// The network's public IPv4 and IPv6 addresses and provider.
    #[command(alias = "wanip")]
    Wan,
    /// Find every DHCP server answering here: more than one is trouble.
    Dhcp {
        /// Seconds to listen for offers.
        #[arg(long, value_name = "SECONDS", default_value_t = 5)]
        time: u64,
    },
    /// Find the Sonos speakers here, how they're grouped and bonded.
    Sonos {
        /// Seconds to listen for answers.
        #[arg(long, value_name = "SECONDS", default_value_t = 3)]
        time: u64,
        /// Search again and again: a line a change.
        #[arg(long, conflicts_with = "report")]
        watch: bool,
        /// Also sweep the subnet for Sonos that didn't answer.
        #[arg(long)]
        sweep: bool,
    },
    /// Wake a machine by its MAC with a Wake-on-LAN magic packet.
    #[command(alias = "wake")]
    Wol {
        /// Like aa:bb:cc:dd:ee:ff, aabb.ccdd.eeff or aabbccddeeff.
        #[arg(value_name = "MAC", required = true)]
        macs: Vec<String>,
        /// The subnet's broadcast.
        #[arg(long, value_name = "ADDRESS", default_value_t = Ipv4Addr::BROADCAST)]
        broadcast: Ipv4Addr,
        /// UDP port, 7 for some cards.
        #[arg(long, value_name = "PORT", default_value_t = wake::PORT)]
        port: u16,
    },
    /// Replace this binary with the latest release's, if it is newer.
    Update,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    match args.mode {
        Mode::Sweep { subnet, filter } => {
            let subnet = scan::subnet::choose(subnet.as_deref())?;
            let runtime = tokio::runtime::Runtime::new()?;
            let filter = filter.join(", ");
            if let Some(path) = &args.report {
                return report::sweep::write(&runtime, subnet, &filter, path);
            }
            if args.plain {
                return ui::plain::run(&runtime, subnet, &filter);
            }
            ui::app::run(&runtime, subnet, filter)
        }
        Mode::Wireless { scan_for } => {
            if !(1..=60).contains(&scan_for) {
                bail!("--scan-for is 1 to 60 seconds");
            }
            let runtime = tokio::runtime::Runtime::new()?;
            if let Some(path) = &args.report {
                return report::wireless::write(&runtime, path, scan_for);
            }
            if args.plain {
                return ui::plain::wireless(&runtime);
            }
            ui::wireless::run(&runtime)
        }
        Mode::Speed { count, wait } => {
            if count == 0 {
                bail!("--count for speed is how many runs: 1 or more");
            }
            let wait = Duration::from_secs(wait);
            if let Some(path) = &args.report {
                return report::speedtest::write(path, count, wait);
            }
            if args.plain {
                return ui::plain::speedtest(count, wait);
            }
            ui::speedtest::run(count, wait)
        }
        Mode::Ping { hosts, count, wait } => {
            let (targets, gateway_found) = match hosts.as_slice() {
                [] => ping::target::defaults(),
                hosts => (
                    hosts
                        .iter()
                        .map(|host| ping::target::choose(host))
                        .collect::<anyhow::Result<_>>()?,
                    true,
                ),
            };
            // The screen shows it in its headline; printed, it goes to stderr ahead of the pings.
            let note = (!gateway_found).then_some(ping::target::NO_GATEWAY);
            if let Some(note) = note
                && (args.plain || args.report.is_some())
            {
                eprintln!("# {note}");
            }
            let wait = Duration::from_millis(wait);
            if let Some(path) = &args.report {
                let count = count.unwrap_or(10);
                if count == 0 {
                    bail!("a report needs pings that end: give --count 1 or more");
                }
                return report::ping::write(path, &targets, count, wait);
            }
            let count = count.unwrap_or(0);
            if args.plain {
                return ui::plain::ping(&targets, count, wait);
            }
            ui::ping::run(&targets, count, wait, note)
        }
        Mode::Trace { host, count, wait } => {
            let target = ping::target::choose(&host)?;
            let wait = Duration::from_millis(wait);
            if args.report.is_some() || args.plain {
                let count = count.unwrap_or(10);
                if count == 0 {
                    bail!("--plain and --report need rounds that end: give --count 1 or more");
                }
                if let Some(path) = &args.report {
                    return report::trace::write(path, &target, count, wait);
                }
                return ui::plain::trace(&target, count, wait);
            }
            ui::trace::run(&target, count.unwrap_or(0), wait)
        }
        Mode::Lanspeed {
            serve,
            connect,
            port,
            tcp: _,
            udp,
            upload,
            download,
            time,
            streams,
            interval,
            bitrate,
            count,
            wait,
        } => {
            if serve {
                if args.report.is_some() {
                    bail!("--serve has nothing to report; --report goes with --connect");
                }
                if args.plain {
                    return ui::plain::lanspeed_serve(port);
                }
                return ui::lanspeed_serve::serve(port);
            }
            if count == 0 {
                bail!("--count for lanspeed is how many runs: 1 or more");
            }
            if !(1..=64).contains(&streams) {
                bail!("--streams is 1 to 64");
            }
            if !(0.1..=3600.0).contains(&time) || !(0.1..=3600.0).contains(&interval) {
                bail!("--time and --interval are 0.1 to 3600 seconds");
            }
            if !bitrate.is_finite() || bitrate < 0.0 {
                bail!("--bitrate is 0 or more");
            }
            let host = connect.unwrap_or_default();
            let settings = lanspeed::runs::Settings {
                server: lanspeed::runs::resolve(&host, port)?,
                host,
                protocol: match udp {
                    true => lanspeed::wire::Protocol::Udp,
                    false => lanspeed::wire::Protocol::Tcp,
                },
                directions: match (upload, download) {
                    (true, _) => vec![lanspeed::wire::Direction::Upload],
                    (_, true) => vec![lanspeed::wire::Direction::Download],
                    _ => vec![
                        lanspeed::wire::Direction::Upload,
                        lanspeed::wire::Direction::Download,
                    ],
                },
                streams,
                seconds: Duration::from_secs_f32(time),
                interval: Duration::from_secs_f32(interval),
                mbps: bitrate,
            };
            let wait = Duration::from_secs(wait);
            if let Some(path) = &args.report {
                return report::lanspeed::write(path, settings, count, wait);
            }
            if args.plain {
                return ui::plain::lanspeed(settings, count, wait);
            }
            ui::lanspeed::run(settings, count, wait)
        }
        Mode::Dns {
            name,
            types,
            server,
            authoritative,
            tcp,
            whois,
        } => {
            let lookups = dns::lookup::lookups(&name, &types, &server, authoritative, tcp)?;
            let whois = whois.then(|| dns::whois::whois(&name));
            if let Some(path) = &args.report {
                return report::dns::write(path, &lookups, whois.as_ref());
            }
            ui::dns::print(&lookups, whois.as_ref(), args.plain);
            Ok(())
        }
        Mode::Cidr { subnet, mask } => {
            if args.report.is_some() {
                bail!("cidr has nothing to report: it prints the subnet worked out");
            }
            let typed = match mask {
                Some(mask) => format!("{subnet} {mask}"),
                None => subnet,
            };
            ui::calc::print(&calc::parse(&typed)?, args.plain);
            Ok(())
        }
        Mode::Wan => {
            if args.report.is_some() {
                bail!("wan has nothing to report: it prints the public addresses");
            }
            let wan = wanip::find();
            if let (Err(why), Err(_)) = (&wan.v4, &wan.v6) {
                bail!("no public address came back: {why}");
            }
            ui::wanip::print(&wan, args.plain);
            Ok(())
        }
        Mode::Dhcp { time } => {
            if !(1..=60).contains(&time) {
                bail!("--time is 1 to 60 seconds");
            }
            let runtime = tokio::runtime::Runtime::new()?;
            let survey = dhcp::survey(&runtime, Duration::from_secs(time))?;
            if let Some(path) = &args.report {
                return report::dhcp::write(path, &survey);
            }
            ui::dhcp::print(&survey, args.plain);
            Ok(())
        }
        Mode::Sonos { time, watch, sweep } => {
            if !(1..=30).contains(&time) {
                bail!("--time is 1 to 30 seconds");
            }
            let listen = Duration::from_secs(time);
            let runtime = match sweep {
                true => Some((
                    tokio::runtime::Runtime::new()?,
                    scan::subnet::choose(None)?.net,
                )),
                false => None,
            };
            let sweep = runtime.as_ref().map(|(runtime, net)| (runtime, *net));
            if watch {
                return ui::sonos::watch(listen, sweep, args.plain);
            }
            let survey = sonos::survey(listen, sweep)?;
            if let Some(path) = &args.report {
                return report::sonos::write(path, &survey);
            }
            ui::sonos::print(&survey, args.plain);
            Ok(())
        }
        Mode::Wol {
            macs,
            broadcast,
            port,
        } => {
            if args.report.is_some() {
                bail!("wol has nothing to report: it sends a packet and nothing answers");
            }
            // Every MAC is read before any is sent, so a typo doesn't leave half of them sent.
            let macs = macs
                .iter()
                .map(|typed| match scan::hosts::normalize_mac(typed) {
                    Some(mac) => Ok(mac),
                    None => bail!("{typed} isn't a MAC address, like aa:bb:cc:dd:ee:ff"),
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            for mac in &macs {
                wake::send(mac, broadcast, port)?;
                println!("sent a wake packet to {mac} · {broadcast}:{port}");
            }
            Ok(())
        }
        Mode::Update => {
            if args.report.is_some() {
                bail!("update has nothing to report: it replaces this binary");
            }
            println!("{}", update::run()?);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn command_line_is_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn modes_are_typed_as_flags() {
        let args = Args::try_parse_from([
            brand::BIN,
            "--plain",
            "ping",
            "1.1.1.1",
            "192.168.1.1",
            "--wait",
            "250",
        ])
        .expect("a ping with its options");
        assert!(args.plain);
        assert!(matches!(
            args.mode,
            Mode::Ping {
                ref hosts,
                count: None,
                wait: 250
            } if hosts.len() == 2
        ));
        let six = [
            "ping", "1.1.1.1", "1.1.1.2", "1.1.1.3", "1.1.1.4", "1.1.1.5", "1.1.1.6",
        ];
        assert!(Args::try_parse_from([brand::BIN].into_iter().chain(six)).is_err());
        assert!(Args::try_parse_from([brand::BIN, "wireless", "--count", "3"]).is_err());
        assert!(
            Args::try_parse_from([brand::BIN, "sweep", "--report", "a.pdf", "--plain"]).is_err()
        );
        let dns = [
            "dns",
            "example.com",
            "--type",
            "a,mx",
            "--server",
            "1.1.1.1",
            "--whois",
        ];
        let args = Args::try_parse_from([brand::BIN].into_iter().chain(dns)).expect("a lookup");
        assert!(matches!(
            args.mode,
            Mode::Dns { ref types, whois: true, .. } if types == &["a", "mx"]
        ));
        let trace = ["trace", "192.168.1.1", "--count", "5"];
        let args = Args::try_parse_from([brand::BIN].into_iter().chain(trace)).expect("a trace");
        assert!(matches!(
            args.mode,
            Mode::Trace { ref host, count: Some(5), wait: 1000 } if host == "192.168.1.1"
        ));
        assert!(Args::try_parse_from([brand::BIN, "trace"]).is_err());
        let lanspeed = [
            "lanspeed",
            "--connect",
            "192.168.1.20",
            "--udp",
            "--streams",
            "4",
        ];
        let args = Args::try_parse_from([brand::BIN].into_iter().chain(lanspeed)).expect("a test");
        assert!(matches!(
            args.mode,
            Mode::Lanspeed {
                serve: false,
                udp: true,
                streams: 4,
                port: 5201,
                ..
            }
        ));
        // One end or the other, not neither and not both.
        assert!(Args::try_parse_from([brand::BIN, "lanspeed"]).is_err());
        let both = ["lanspeed", "--serve", "--connect", "192.168.1.20"];
        assert!(Args::try_parse_from([brand::BIN].into_iter().chain(both)).is_err());
        assert!(Args::try_parse_from([brand::BIN, "lanspeed", "--serve", "--port", "7"]).is_ok());
        let wol = ["wol", "aa-bb-cc-dd-ee-ff", "--broadcast", "192.168.1.255"];
        let args = Args::try_parse_from([brand::BIN].into_iter().chain(wol)).expect("a wol");
        assert!(matches!(
            args.mode,
            Mode::Wol { ref macs, port: 9, .. } if macs.len() == 1
        ));
        // A MAC is needed, and the broadcast address is an address.
        assert!(Args::try_parse_from([brand::BIN, "wol"]).is_err());
        let cidr = ["cidr", "192.168.1.0", "255.255.252.0"];
        let args = Args::try_parse_from([brand::BIN].into_iter().chain(cidr)).expect("a subnet");
        assert!(matches!(args.mode, Mode::Cidr { mask: Some(_), .. }));
        assert!(matches!(
            Args::try_parse_from([brand::BIN, "wan", "--plain"]).map(|args| args.mode),
            Ok(Mode::Wan)
        ));
        // The old names still work, unlisted.
        assert!(matches!(
            Args::try_parse_from([brand::BIN, "wanip"]).map(|args| args.mode),
            Ok(Mode::Wan)
        ));
        assert!(matches!(
            Args::try_parse_from([brand::BIN, "dhcp", "--time", "3"]).map(|args| args.mode),
            Ok(Mode::Dhcp { time: 3 })
        ));
        assert!(matches!(
            Args::try_parse_from([brand::BIN, "sonos", "--plain"]).map(|args| args.mode),
            Ok(Mode::Sonos {
                time: 3,
                watch: false,
                sweep: false
            })
        ));
        let watch = ["sonos", "--watch", "--report", "a.pdf"];
        assert!(Args::try_parse_from([brand::BIN].into_iter().chain(watch)).is_err());
        assert!(matches!(
            Args::try_parse_from([brand::BIN, "update"]).map(|args| args.mode),
            Ok(Mode::Update)
        ));
        let named = ["wol", "aa:bb:cc:dd:ee:ff", "--broadcast", "lan"];
        assert!(Args::try_parse_from([brand::BIN].into_iter().chain(named)).is_err());
    }
}
