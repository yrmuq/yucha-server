# Server map

- `src/main.rs` accepts Tokio TCP connections, negotiates TLS with rustls, frames commands and schedules storage jobs.
- `src/config.rs` parses CLI options and channel-scoped `YUCHA_*` environment variables, and implements Syncplay-compatible password and managed room verification.
- `src/limits.rs` tracks connection and authentication limits by network and provides token buckets.
- `src/hub.rs` owns room membership, messaging, rate-limited private nudges, readiness, controller permissions and shared playlists.
- `src/playback.rs` maintains playback clocks, latency measurements and message acknowledgements.
- `src/storage.rs` loads permanent rooms and persists room and client version snapshots with SQLite.
- `tests/protocol.py` exercises real TCP sessions, TLS and restart behavior. `tests/official.py` runs the upstream Twisted protocol with simulated player callbacks.
- `Dockerfile` builds and tests the Rust executable. `tests/image.sh` checks the resulting container.
- `.github/project.yml` and `.github/workflows/` connect the Docker profile to reusable build, release, scan and synchronization jobs.
- `docs/errors.md` lists server error codes.
