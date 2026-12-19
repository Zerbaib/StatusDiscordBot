# StatusDiscordBot

A Discord bot, written in Rust, that pings a list of servers and keeps one status
embed up to date in a channel. The owner gets a DM when a server goes down and
when it comes back.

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
| `emojis` | Text shown for each state (`on`, `idle`, `off`, `not_here`) |

`config.json` and `servers.json` from the Python version still work as they are.

## Commands

All commands are owner-only and answer privately.

- `/add name ip`: add a server (IP or hostname, IPv4 or IPv6)
- `/remove server`: remove a server
- `/maintenance server option`: toggle `idle` (orange) or `not_here` (grey)
- `/list`: show the configured servers

## Ping permissions

The bot sends ICMP pings. On Linux this works without root when
`net.ipv4.ping_group_range` includes your group (the default on most recent
distributions). Otherwise `script.sh` gives the binary `CAP_NET_RAW` with
`sudo setcap`, or you can run it as root.
