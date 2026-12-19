# StatusDiscordBot

A Discord bot, written in Rust, that keeps one status panel (a single embed,
edited in place) up to date in a channel. The owner gets a DM when something
goes down and when it comes back.

Two modes:

- **RackLine mode** (when `rackline.url` is set): the panel follows a
  [RackLine](https://github.com/Zerbaib/RackLine) status page (`rl status --serve`)
  live, through its JSON API. RackLine does the checks; the bot only reads them.
- **Ping mode** (otherwise): the bot pings its own list of servers.

## Start

```bash
./script.sh          # builds in release mode, then starts the bot
./script.sh build    # build only
```

Needs Rust ([rustup.rs](https://rustup.rs)). The first start writes `config.json`
and stops: fill it in, then run `./script.sh` again.

## config.json

| Key | Meaning |
| --- | --- |
| `TOKEN` | Bot token |
| `CHAN_ID` | Channel where the status embed is posted |
| `MSG_ID` | Status message id (filled in by the bot) |
| `YOUR_ID` | Your Discord user id: the only user allowed to run commands, and who gets alerts |
| `sec_loop` | Seconds between two checks (minimum 5) |
| `fail_threshold` | Failed checks in a row before an alert is sent (default 2) |
| `emojis` | Ping mode: text shown for each state (`on`, `idle`, `off`, `not_here`) |
| `rackline.url` | Address of `rl status --serve` (e.g. `http://127.0.0.1:8484` or `https://status.zerbaib.fr`). Empty: ping mode |
| `rackline.page_url` | Public status page, for the panel's link and button. Empty: `rackline.url` when it is https |
| `rackline.poll_s` | Seconds between two reads of the API (default 10, minimum 5) |

## RackLine mode

```json
"rackline": { "url": "http://127.0.0.1:8484", "page_url": "https://status.zerbaib.fr", "poll_s": 10 }
```

Every `poll_s` seconds the bot reads `GET /api/statut.json`. When RackLine has
produced a new report, the panel is edited:

- colour and headline from `global.etat` (operational, degraded, outage), with
  a live "updated … ago" timestamp;
- incidents in progress first, then one block per public group: state, latency,
  30-day uptime, and for an offline service since when and why;
- a "Page de statut" button when there is a public address.

The owner gets a DM when a service goes `hors_ligne` and when it is back
`en_ligne` (with how long it was down). RackLine already waits for two failed
checks in a row, so there is no extra threshold. A restart of the bot does not
resend alerts. If the API cannot be read `fail_threshold` times in a row, the
panel turns grey with the last known data, and the owner gets a DM; another
one when it answers again.

Services are published in RackLine (TUI: key `P`, GUI: Settings › Status page),
so `/add`, `/remove` and `/maintenance` are disabled in this mode; `/list`
shows the services read from RackLine. No ICMP permission is needed.

`config.json` and `servers.json` from the Python version still work as they are.

## Commands

All commands are owner-only and answer privately. In RackLine mode only `/list`
is used (see above).

- `/add name ip`: add a server (IP or hostname, IPv4 or IPv6)
- `/remove server`: remove a server
- `/maintenance server option`: toggle `idle` (orange) or `not_here` (grey)
- `/list`: show the configured servers

## Ping permissions

Ping mode only. The bot sends ICMP pings. On Linux this works without root when
`net.ipv4.ping_group_range` includes your group (the default on most recent
distributions). Otherwise `script.sh` gives the binary `CAP_NET_RAW` with
`sudo setcap`, or you can run it as root.
