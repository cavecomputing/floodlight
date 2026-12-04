<p align="center">
  <img src="assets/logo.svg" alt="Floodlight" width="128">
</p>

<p align="center">
  Shine a light on the network around you, from the terminal.
</p>


Floodlight is a small terminal tool that looks at the network this machine is on. It finds every
device on your subnet, with its MAC, maker and name, so the camera or switch you just plugged in
turns up by the MAC on its label. And it lists the WiFi networks around you and how their channels
crowd each other, so you can pick the quietest one. And it tests the internet connection's
download, upload, latency and jitter against Cloudflare. And it pings up to five hosts over and over,
graphing every round trip and counting the ones lost. And it looks names up in DNS, saying which
server answered, how fast and whether authoritatively, and who registered the domain. And it
measures the throughput between two machines on the LAN, iperf-style, one serving and one
connecting, over TCP or UDP.

Each feature is a mode, typed as a word: `floodlight ping`, `floodlight speed`. `floodlight`
on its own lists the modes and the options they share; `floodlight <mode> --help` shows that
mode's own options. Every mode is described, with examples, in [docs/modes.md](docs/modes.md).

| Mode | What it does |
|---|---|
| [`sweep`](docs/modes.md#sweep) | every address on a subnet that answered, with MAC, maker and name |
| [`wireless`](docs/modes.md#wireless) | the WiFi networks heard, their channels and how they overlap |
| [`speed`](docs/modes.md#speed) | download, upload, latency and jitter, once or `--count` times |
| [`ping`](docs/modes.md#ping) | up to five hosts pinged over and over: every round trip, the ones lost, min, average, max and jitter |
| [`trace`](docs/modes.md#trace) | the route to a host, hop by hop, round after round: each router's round trips and the share lost, and where loss starts |
| [`dns`](docs/modes.md#dns) | a name's records from the system's name server or any other, timed, authoritative or not, and its whois |
| [`lanspeed`](docs/modes.md#lanspeed) | the throughput between this machine and another on the LAN, iperf-style, over TCP or UDP |
| [`cidr`](docs/modes.md#cidr) | a subnet worked out: network, broadcast, usable range, host count, mask and wildcard |
| [`wan`](docs/modes.md#wan) | the network's public IPv4 and IPv6 addresses, its provider and city |
| [`dhcp`](docs/modes.md#dhcp) | every DHCP server handing out addresses here, and what each offers: more than one is a rogue |
| [`sonos`](docs/modes.md#sonos) | the Sonos speakers, how they're grouped, bonded and connected, what each plays, and what looks wrong |
| [`wol`](docs/modes.md#wol) | a Wake-on-LAN magic packet to wake a sleeping machine by its MAC |
| [`update`](docs/modes.md#update) | replace this binary with the latest release, if there is a newer one |

| Shared option | What it does |
|---|---|
| `--plain` | print the table and exit instead of opening the screen |
| [`--report FILE`](docs/modes.md#--report) | write the result as a PDF to hand a client or a manager, then exit |

```bash
floodlight                    # the modes and the shared options
floodlight ping --help        # ping's own options: the hosts, --count, --wait
```

The help is in colour in a terminal and plain when piped or when `NO_COLOR` is set.

It needs no root, uses the tools your OS already has, and runs on Linux, macOS and Windows.

## Quick start

All you need is [Rust](https://rustup.rs) and a C compiler (`base-devel` on Arch,
`build-essential` on Ubuntu, Xcode's command line tools on macOS, Visual Studio Build Tools on
Windows).

```bash
cargo install --git https://github.com/cavecomputing/floodlight
floodlight sweep
```

`cargo install` builds the release binary and puts it in `~/.cargo/bin`, which rustup already
added to your `PATH`. Run the same command again to update.

## Building from a clone

```bash
git clone https://github.com/cavecomputing/floodlight.git
cd floodlight
cargo run -- sweep          # a debug build, straight from the source
cargo install --path .      # or install it, like the quick start does
```

On Linux, copying a row needs `wl-copy` (wl-clipboard), `xclip` or `xsel`.

## Licence

MIT. The maker registry in `assets/oui.csv` is the IEEE's public MA-L list.
