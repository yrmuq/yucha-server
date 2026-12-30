<div align="center">
<h1>Yucha Server</h1>

[![License: GPL-3.0-only](https://img.shields.io/badge/License-GPL--3.0--only-blue.svg)](LICENSE)
[![Latest stable release](https://img.shields.io/github/v/release/yrmuq/yucha-server)](https://github.com/yrmuq/yucha-server/releases/latest)
</div>

---

> [!NOTE]
> Yucha Server is in active development.

---

Yucha Server coordinates playback across Yucha and [Syncplay](https://syncplay.pl/) clients. Each participant plays their own media. The Rust server uses Tokio to exchange control messages and keep slow connections from holding up a room.

## Features

- Synchronized pause, resume and seeking with network delay compensation.
- Shared playlists, chat, readiness and managed rooms with separate controller permissions.
- Optional room isolation, SQLite persistence and a permanent room list.
- IPv4, IPv6 and STARTTLS on the same TCP port.
- Bounded queues, connection limits and increasing delays after repeated authentication failures.

---

<details>
<summary><h2>Configuration</h2></summary>

Input | Action
--- | ---
`YUCHA_PASSWORD`, `--password` | Require a server password. Without a password the standalone server allows open access.
`YUCHA_SALT`, `--salt` | Set a private salt for managed rooms. Keep it unchanged when updating.
`YUCHA_MOTD`, `--motd` | Set an inline UTF-8 welcome template with `$username`, `$room`, `$userIp` and `$version`.
`YUCHA_MOTD_FILE`, `--motd-file PATH` | Load a UTF-8 welcome template from a file.
`YUCHA_ISOLATE_ROOMS`, `--isolate-rooms` | Limit user lists and presence updates to the current room.
`YUCHA_PERSISTENT` | Persist playlists, current entries and positions to `rooms.sqlite` in `/data`. Rooms ending in `-temp` stay in memory.
`YUCHA_ROOMS_DB_FILE`, `--rooms-db-file PATH` | Persist rooms to a custom SQLite path (overrides `YUCHA_PERSISTENT`).
`YUCHA_STATS` | Record connected client versions once an hour to `stats.sqlite` in `/data`.
`YUCHA_STATS_DB_FILE`, `--stats-db-file PATH` | Record client version statistics to a custom SQLite path (overrides `YUCHA_STATS`).
`YUCHA_PERMANENT_ROOMS_FILE`, `--permanent-rooms-file PATH` | Keep one room per line available even when empty.
`YUCHA_TLS`, `--tls DIR` | Enable STARTTLS (`on` uses `/tls`, `off` disables, or set a custom directory with `cert.pem`, `privkey.pem` and optional `chain.pem`). Checks for changes every 30 seconds.
`YUCHA_REQUIRE_TLS`, `--require-tls` | Reject plaintext sessions. Requires TLS to be enabled.
`YUCHA_DISABLE_CHAT`, `--disable-chat` | Disable room chat.
`YUCHA_DISABLE_READY`, `--disable-ready` | Disable readiness indicators.
`YUCHA_PORT`, `--port` | Listen on TCP port `8999` by default.
`YUCHA_IPV4_ONLY`, `YUCHA_IPV6_ONLY`, `--ipv4-only`, `--ipv6-only` | Restrict listening to one address family.
`YUCHA_INTERFACE_IPV4`, `YUCHA_INTERFACE_IPV6`, `--interface-ipv4`, `--interface-ipv6` | Bind to a particular address.
`YUCHA_MAX_CHAT_MESSAGE_LENGTH`, `--max-chat-message-length` | Limit chat messages to 150 characters by default.
`YUCHA_MAX_USERNAME_LENGTH`, `--max-username-length` | Limit the requested username to 16 characters by default.
`YUCHA_MAX_CONNECTIONS`, `YUCHA_MAX_PER_IP`, `--max-connections`, `--max-per-ip` | Allow up to 128 simultaneous connections and 16 per IPv4 address or IPv6 /64 by default.

Boolean environment variables accept `on`/`off`, `true`/`false`, `1`/`0` or `yes`/`no` (case-insensitive). Command-line flags override environment variables. Development builds use the `YUCHA_DEV_` prefix instead of `YUCHA_`.

Protect the password and salt as separate secrets. A temporary salt changes when the server restarts. Use TLS and `YUCHA_REQUIRE_TLS=on` (`--require-tls`) on untrusted networks. Older clients without STARTTLS support require a trusted network.

Each room holds up to 32 clients. The server supports up to 256 rooms. A user list prioritizes the current room and may omit entries when it reaches the protocol's 16 KiB line limit. See [server errors](docs/errors.md) for diagnostic codes.

</details>

---

## Installation & Usage

### Architecture & Format Support

Architecture | Status
--- | ---
Linux amd64 | ✅
Linux arm64 | ✅

### Release Scheme

Manual releases follow semantic versioning. The Friday update job checks compatible dependency and Ubuntu package updates. See the [latest release](https://github.com/yrmuq/yucha-server/releases/latest) and [all releases](https://github.com/yrmuq/yucha-server/releases).

### Docker / Self-Hosting

Save [docker-compose.yml](docker-compose.yml) and copy [.env.example](.env.example) to `.env` in the same directory. Replace the password and salt placeholders with separate random values. Restrict access to `.env` and include it in your secure backups.

The Compose file uses `image: ghcr.io/yrmuq/yucha-server:${APP_TAG:-latest}`. It publishes TCP port `8999` and starts in plaintext mode. For public access follow the [TLS deployment instructions](docs/security.md) before starting the service. On a private trusted network run the following commands.

```sh
docker compose pull
docker compose up -d
```

Connect to the host on port `8999`, enter the server password and choose the same room as the other participants.

Container Path | Purpose
--- | ---
`/data` | The named volume stores the room database. Back it up with the server stopped.
`/tls` | Optional host directory holding the certificate chain and private key.

To update, run the two commands again. Leaving `APP_TAG` empty tracks the latest stable image, including major versions. Set it to a published version tag to stay on that version. Updates retain the database in the named volume.

---

## License & Attribution

Yucha Server is licensed under [GPL-3.0-only](LICENSE).

Component | Upstream | License | Integration Details
--- | --- | --- | ---
Syncplay | [Syncplay/syncplay](https://github.com/Syncplay/syncplay) | `Apache-2.0` | Reference behavior for the wire protocol and managed room naming.
Tokio | [tokio-rs/tokio](https://github.com/tokio-rs/tokio) | `MIT` | Asynchronous network runtime.
rustls | [rustls/rustls](https://github.com/rustls/rustls) | `Apache-2.0 OR ISC OR MIT` | TLS sessions.
aws-lc-rs | [aws/aws-lc-rs](https://github.com/aws/aws-lc-rs) | `ISC AND (Apache-2.0 OR ISC)` | Rust interface to the AWS-LC cryptographic provider.
SQLite | [sqlite/sqlite](https://github.com/sqlite/sqlite) | Public domain | Embedded room and statistics storage via `rusqlite`.
