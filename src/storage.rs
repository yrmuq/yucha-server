use crate::{
    config::Options,
    playback::{Playback, timestamp},
};
use rusqlite::{Connection, params};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    time::{Duration, Instant},
};

pub const ROOM_LIMIT: usize = 256;

#[derive(Default)]
pub struct Room {
    pub clock: Playback,
    pub playlist: Vec<String>,
    pub index: Option<usize>,
    pub permanent: bool,
    pub dirty: bool,
}

pub fn temporary(name: &str) -> bool {
    let lowercase = name.to_lowercase();
    lowercase.ends_with("-temp") || lowercase.contains("-temp:")
}

pub fn valid_playlist(files: &[String]) -> bool {
    files.len() <= 250
        && files.iter().all(|s| !s.contains(['\r', '\n', '\0']))
        && files.iter().map(|s| s.chars().count()).sum::<usize>() <= 10_000
        && serde_json::to_vec(files).is_ok_and(|msg| msg.len() < 15_800)
}

pub type Rooms = BTreeMap<String, Room>;

pub struct Storage {
    rooms: Option<Connection>,
    stats: Option<Connection>,
    next_stats: Instant,
}

pub struct Snapshot {
    pub name: String,
    pub playlist: String,
    pub index: Option<usize>,
    pub position: f64,
}

impl Storage {
    pub fn open(opts: &Options, rooms: &mut Rooms) -> Result<Self, Box<dyn Error>> {
        let db = opts
            .rooms_db_file
            .as_ref()
            .map(Connection::open)
            .transpose()?;
        let stats = opts
            .stats_db_file
            .as_ref()
            .map(Connection::open)
            .transpose()?;
        if let Some(conn) = &db {
            conn.execute_batch("CREATE TABLE IF NOT EXISTS persistent_rooms (
                name TEXT PRIMARY KEY, playlist TEXT, playlistIndex INTEGER, position REAL, lastSavedUpdate INTEGER)")?;
            let mut query=conn.prepare("SELECT CAST(name AS TEXT), CAST(playlist AS TEXT), playlistIndex, position FROM persistent_rooms")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                let playlist: String = row.get(1)?;
                let files = playlist.lines().map(String::from).collect::<Vec<_>>();
                let position: f64 = row.get(3)?;
                if name.is_empty()
                    || name.chars().count() > 35
                    || !valid_playlist(&files)
                    || rooms.len() >= ROOM_LIMIT
                    || !position.is_finite()
                {
                    return Err("Invalid stored room or room limit exceeded".into());
                }
                let index = row
                    .get::<_, Option<i64>>(2)?
                    .and_then(|n| usize::try_from(n).ok());
                let mut room = Room {
                    index: index.filter(|n| *n < files.len()),
                    playlist: files,
                    ..Default::default()
                };
                room.clock.set(position, true, None);
                rooms.insert(name, room);
            }
        }
        if let Some(path) = &opts.permanent_rooms_file {
            for name in fs::read_to_string(path)?
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if name.chars().count() > 35 {
                    return Err("Permanent room names cannot exceed 35 characters".into());
                }
                rooms.entry(name.into()).or_default().permanent = true;
                if rooms.len() > ROOM_LIMIT {
                    return Err("Permanent room limit exceeded".into());
                }
            }
        }
        if let Some(conn) = &stats {
            conn.execute_batch("CREATE TABLE IF NOT EXISTS clients_snapshots (snapshot_time INTEGER, version TEXT)")?;
        }
        Ok(Self {
            rooms: db,
            stats,
            next_stats: Instant::now() + Duration::from_secs(5),
        })
    }

    pub fn save(&mut self, data: &[Snapshot], clients: &[String]) -> rusqlite::Result<()> {
        let now = timestamp() as i64;
        if let Some(conn) = &mut self.rooms
            && !data.is_empty()
        {
            let tx = conn.transaction()?;
            for room in data {
                if room.playlist.is_empty() {
                    tx.execute("DELETE FROM persistent_rooms WHERE name=?1", [&room.name])?;
                } else {
                    tx.execute(
                        "INSERT OR REPLACE INTO persistent_rooms
                        (name,playlist,playlistIndex,position,lastSavedUpdate) VALUES (?,?,?,?,?)",
                        params![
                            room.name,
                            room.playlist,
                            room.index.map(|n| n as i64),
                            room.position,
                            now
                        ],
                    )?;
                }
            }
            tx.commit()?;
        }
        if let Some(conn) = &mut self.stats
            && Instant::now() >= self.next_stats
        {
            let tx = conn.transaction()?;
            for version in clients {
                tx.execute(
                    "INSERT INTO clients_snapshots VALUES (?,?)",
                    params![now, version],
                )?;
            }
            tx.commit()?;
            self.next_stats = Instant::now() + Duration::from_secs(3600);
        }
        Ok(())
    }
}
