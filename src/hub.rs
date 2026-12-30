use crate::{
    config::{Config, managed, room_code, valid_controller_password},
    limits::{Bucket, Gate},
    playback::{Sync, flag},
    storage::{ROOM_LIMIT, Rooms, Snapshot, temporary, valid_playlist},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, mpsc};

pub const MAX_LINE: usize = 16_384;
pub type Packet = Arc<[u8]>;
pub type Result<T = ()> = std::result::Result<T, &'static str>;
const PROTOCOL: &str = "1.7.6";

pub fn encode(message: &Value) -> Packet {
    let mut line = message.to_string().into_bytes();
    line.extend_from_slice(b"\r\n");
    line.into()
}

fn limited(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn clean_text(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

fn name(value: &Value, n: usize) -> Result<String> {
    let s = value.as_str().unwrap_or_default().trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err("YS020 Invalid name");
    }
    Ok(limited(s, n))
}

fn features(value: &Value, version: &str) -> Value {
    let mut numbers = version
        .split('.')
        .map(|s| s.parse::<u32>().unwrap_or_default());
    let v = (
        numbers.next().unwrap_or_default(),
        numbers.next().unwrap_or_default(),
        numbers.next().unwrap_or_default(),
    );
    let mut features = json!({
        "readiness":v>=(1,3,0),"managedRooms":v>=(1,3,0),"sharedPlaylists":v>=(1,4,0),
        "yuchaNudge":false,"yuchaShare":false,"chat":v>=(1,5,0),"featureList":false,
        "persistentRooms":false,"setOthersReadiness":v>=(1,7,2),"uiMode":"Unknown"
    });
    if let Some(fields) = features.as_object_mut() {
        for (k, v) in fields {
            if k == "uiMode" {
                if matches!(value[k].as_str(), Some("GUI" | "CLI")) {
                    *v = value[k].clone();
                }
            } else if let Some(x) = flag(&value[k]) {
                *v = json!(x);
            }
        }
    }
    features
}

fn motd(template: &str, ip: IpAddr, user: &str, room: &str) -> String {
    let mut output = String::new();
    let mut text = template.trim_start_matches('\u{feff}');
    let addr = ip.to_string();
    while let Some((before, after)) = text.split_once('$') {
        output.push_str(before);
        text = after;
        for (key, value) in [
            ("$", "$"),
            ("userIp", &addr[..]),
            ("username", user),
            ("room", room),
            ("version", PROTOCOL),
        ] {
            if let Some(rest) = after
                .strip_prefix(key)
                .or_else(|| after.strip_prefix(&format!("{{{key}}}")))
            {
                output.push_str(value);
                text = rest;
                break;
            }
        }
        if after == text {
            output.push('$');
        }
        if output.len() > 10_000 {
            return String::new();
        }
    }
    output.push_str(text);
    if json!(output).to_string().len() > 12_000 {
        return String::new();
    }
    output
}

pub struct Peer {
    tx: mpsc::Sender<Packet>,
    wake: Arc<Notify>,
    failed: std::sync::atomic::AtomicBool,
    ip: IpAddr,
    username: String,
    version: String,
    room: String,
    file: Value,
    features: Value,
    ready: Option<bool>,
    controller: bool,
    sync: Sync,
    last_state: Instant,
    messages: Bucket,
    chats: Bucket,
    nudges: Bucket,
    alerts: Bucket,
    changes: Bucket,
}

impl Peer {
    fn controls(&self) -> bool {
        self.controller || managed(&self.room).is_none()
    }
    fn has_file(&self) -> bool {
        self.file
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| !n.is_empty())
    }
    fn send(&self, line: &Packet) {
        if line.len() > MAX_LINE + 2 || self.tx.try_send(line.clone()).is_err() {
            self.failed
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.wake.notify_one();
        }
    }
    fn reply(&self, v: Value) {
        self.send(&encode(&v));
    }
    fn update(&self, event: Value) -> Value {
        let mut info = json!({"room":{"name":self.room}});
        if !event.is_null() {
            info["event"] = event;
        } else if self.has_file() {
            info["file"] = self.file.clone();
        }
        json!({"Set":{"user":{(&self.username):info}}})
    }
    fn file_update(&self) -> Value {
        json!({"Set":{"user":{(&self.username):{"room":{"name":self.room},"file":self.file}}}})
    }
    fn ready_event(&self, manual: bool, by: Option<&str>) -> Value {
        let mut ready =
            json!({"username":self.username,"isReady":self.ready,"manuallyInitiated":manual});
        if let Some(by) = by {
            ready["setBy"] = json!(by);
        }
        json!({"Set":{"ready":ready}})
    }
    fn controller_event(&self, success: bool) -> Value {
        json!({"Set":{"controllerAuth":{"user":self.username,"room":self.room,"success":success}}})
    }
}

pub struct Hub {
    config: Config,
    pub gate: Gate,
    pub rooms: Rooms,
    clients: BTreeMap<u64, Peer>,
    sequence: u64,
}

impl Hub {
    pub fn new(config: Config, rooms: Rooms) -> Self {
        let gate = Gate::new(config.opts.max_connections, config.opts.max_per_ip);
        Self {
            config,
            gate,
            rooms,
            clients: BTreeMap::new(),
            sequence: 0,
        }
    }

    fn server_features(&self) -> Value {
        let o = &self.config.opts;
        json!({"yuchaNudge":true,"isolateRooms":o.isolate_rooms,"readiness":!o.disable_ready,"chat":!o.disable_chat,
            "managedRooms":true,"persistentRooms":o.rooms_db_file.is_some(),"sharedPlaylists":true,
            "maxChatMessageLength":o.max_chat_message_length,"maxUsernameLength":o.max_username_length,
            "maxRoomNameLength":35,"maxFilenameLength":250,"setOthersReadiness":!o.disable_ready})
    }

    fn broadcast(&self, id: u64, local: bool, except_self: bool, message: Value) {
        let packet = encode(&message);
        let room = &self.clients[&id].room;
        for (&other, p) in &self.clients {
            if except_self && id == other {
                continue;
            }
            if (local || self.config.opts.isolate_rooms) && &p.room != room {
                continue;
            }
            p.send(&packet);
        }
    }

    fn unique_name(&self, mut username: String) -> Result<String> {
        let max_len = self.config.opts.max_username_length as usize;
        let names = self
            .clients
            .values()
            .map(|p| p.username.to_lowercase())
            .collect::<HashSet<_>>();
        let mut suffix = 1usize;
        while names.contains(&username.to_lowercase()) {
            if username.chars().count() < max_len {
                username.push('_');
            } else {
                let digits = suffix.to_string();
                if digits.len() > max_len {
                    return Err("YS020 Invalid name");
                }
                let remaining = max_len - digits.len();
                username = limited(&username, remaining) + &digits;
                suffix += 1;
            }
        }
        Ok(username)
    }

    fn ensure_space(&self, room: &str) -> Result {
        if !self.rooms.contains_key(room) && self.rooms.len() >= ROOM_LIMIT {
            return Err("YS021 Room limit reached");
        }
        if self.clients.values().filter(|p| p.room == room).count() >= 32 {
            return Err("YS022 Room is full");
        }
        Ok(())
    }

    pub fn login(
        &mut self,
        hello: &Value,
        ip: IpAddr,
        addr: IpAddr,
        tx: mpsc::Sender<Packet>,
        wake: Arc<Notify>,
    ) -> Result<u64> {
        if !self.gate.may_login(ip) {
            return Err("YS023 Try again later");
        }
        if !self.config.authorized(hello["password"].as_str()) {
            self.gate.failure(ip);
            return Err("YS024 Invalid server password");
        }
        let username = self.unique_name(name(
            &hello["username"],
            self.config.opts.max_username_length as usize,
        )?)?;
        let room = name(&hello["room"]["name"], 35)?;
        self.ensure_space(&room)?;
        let version = name(hello.get("realversion").unwrap_or(&hello["version"]), 32)?;
        let features = features(&hello["features"], &version);
        let motd = motd(&self.config.motd, addr, &username, &room);
        let peer = Peer {
            ip,
            tx,
            wake,
            username,
            version,
            room: room.clone(),
            features,
            file: json!({}),
            controller: false,
            ready: None,
            sync: Sync::default(),
            failed: Default::default(),
            last_state: Instant::now(),
            messages: Bucket::new(64, 12.0),
            chats: Bucket::new(10, 2.0),
            nudges: Bucket::new(1, 0.2),
            alerts: Bucket::new(1, 0.2),
            changes: Bucket::new(20, 4.0),
        };
        peer.reply(
            json!({"Hello":{"username":peer.username,"room":{"name":room},"version":peer.version,
            "realversion":PROTOCOL,"features":self.server_features(),"motd":motd}}),
        );
        self.sequence += 1;
        let id = self.sequence;
        self.rooms.entry(room).or_default();
        self.clients.insert(id, peer);
        self.join(id, true);
        Ok(id)
    }

    fn join(&mut self, id: u64, first: bool) {
        let peer = &self.clients[&id];
        let announce = first || self.config.opts.isolate_rooms;
        let event = if announce {
            json!({"joined":true,"version":peer.version,"features":peer.features})
        } else {
            Value::Null
        };
        let update = peer.update(event);
        let file_msg = (announce && peer.has_file()).then(|| peer.file_update());
        let ready_msg = peer.ready_event(false, None);
        self.broadcast(id, false, first, update);
        if let Some(msg) = file_msg {
            self.broadcast(id, true, false, msg);
        }
        self.broadcast(id, true, false, ready_msg);
        self.playlist(id);
        let peer = &self.clients[&id];
        for p in self
            .clients
            .values()
            .filter(|p| p.controller && p.room == peer.room)
        {
            peer.reply(p.controller_event(true));
        }
        // Always force initial state so a joining client cannot overwrite an active room clock.
        self.send_state(id, true, true);
    }

    fn playlist(&self, id: u64) {
        let p = &self.clients[&id];
        let room = &self.rooms[&p.room];
        p.reply(json!({"Set":{"playlistChange":{"user":room.clock.by,"files":room.playlist}}}));
        p.reply(json!({"Set":{"playlistIndex":{"user":room.clock.by,"index":room.index}}}));
    }

    fn leave(&mut self, id: u64, disconnect: bool) {
        if disconnect || self.config.opts.isolate_rooms {
            self.broadcast(
                id,
                false,
                true,
                self.clients[&id].update(json!({"left":true})),
            );
        }
        let room = &self.clients[&id].room;
        if self
            .clients
            .iter()
            .any(|(other, p)| *other != id && &p.room == room)
        {
            return;
        }
        let keep = self.config.opts.rooms_db_file.is_some() && !temporary(room);
        let old = self.rooms.get_mut(room).unwrap();
        if old.permanent || (keep && (!old.playlist.is_empty() || old.persisted || old.dirty)) {
            old.clock.set(old.clock.position(), true, None);
            if keep && (!old.playlist.is_empty() || old.persisted) {
                old.dirty = true;
            }
        } else {
            self.rooms.remove(room);
        }
    }

    pub fn disconnect(&mut self, id: u64) {
        if self.clients.contains_key(&id) {
            self.leave(id, true);
            self.clients.remove(&id);
        }
    }

    fn list(&self, id: u64) {
        let me = &self.clients[&id];
        let mut list = json!({});
        let mut bytes = 16;
        let mut add = |room: &str, user: &str, entry: Value| {
            let cost = entry.to_string().len()
                + json!(user).to_string().len()
                + json!(room).to_string().len()
                + 6;
            if bytes + cost <= MAX_LINE {
                bytes += cost;
                list[room][user] = entry;
            }
        };
        let local = self.clients.values().filter(|p| p.room == me.room);
        let other = self
            .clients
            .values()
            .filter(|p| p.room != me.room && !self.config.opts.isolate_rooms);
        for p in local.chain(other) {
            add(
                &p.room,
                &p.username,
                json!({"position":0,"file":p.file,"controller":p.controller,
                "isReady":p.ready,"features":p.features}),
            );
        }
        if me.features["uiMode"] != "CLI" && !self.config.opts.isolate_rooms {
            let occupied = self
                .clients
                .values()
                .map(|p| p.room.as_str())
                .collect::<HashSet<_>>();
            let mut n = 0;
            for (name, room) in &self.rooms {
                if !occupied.contains(name.as_str())
                    && (room.permanent || !room.playlist.is_empty())
                {
                    n += 1;
                    add(
                        name,
                        &" ".repeat(n),
                        json!({"position":0,"file":{},"controller":false,"isReady":true,"features":{}}),
                    );
                }
            }
        }
        me.reply(json!({"List":list}));
    }

    fn send_state(&mut self, id: u64, force: bool, seek: bool) {
        let peer = self.clients.get_mut(&id).unwrap();
        if let Some(state) = peer.sync.state(&self.rooms[&peer.room].clock, force, seek) {
            peer.reply(state);
        }
    }

    fn state(&mut self, id: u64, state: &Value) -> Result {
        if !state.is_object() {
            return Err("YS025 Invalid playback state");
        }
        let peer = self.clients.get_mut(&id).unwrap();
        peer.last_state = Instant::now();
        let room = self.rooms.get_mut(&peer.room).unwrap();
        if let Some((pos, paused, seek)) = peer.sync.update(state, &room.clock) {
            if !peer.changes.take(1) {
                return Err("YS026 Too many room updates");
            }
            if !peer.controls() {
                self.send_state(id, true, true);
            } else {
                let name = peer.room.clone();
                room.clock.set(pos, paused, Some(peer.username.clone()));
                room.dirty = true;
                for p in self.clients.values_mut().filter(|p| p.room == name) {
                    p.sync.sample = None;
                    if let Some(state) = p.sync.state(&room.clock, true, seek) {
                        p.reply(state);
                    }
                }
            }
        }
        Ok(())
    }

    fn nudge(&mut self, id: u64, target: &str) {
        let sender = &self.clients[&id];
        if sender.features["yuchaNudge"] != true || sender.username == target {
            return;
        }
        let Some((&dest, _)) = self.clients.iter().find(|(_, p)| {
            p.room == sender.room && p.username == target && p.features["yuchaNudge"] == true
        }) else {
            return;
        };
        let from = sender.username.clone();
        if self.clients.get_mut(&id).unwrap().nudges.take(1) {
            let recipient = self.clients.get_mut(&dest).unwrap();
            if recipient.alerts.take(1) {
                recipient.reply(json!({"YuchaNudge": from}));
            }
        }
    }

    fn chat(&self, id: u64, text: &str, skip_new: bool) {
        if self.config.opts.disable_chat {
            return;
        }
        let text = clean_text(text, self.config.opts.max_chat_message_length.into());
        if text.is_empty() {
            return;
        }
        let peer = &self.clients[&id];
        let msg = encode(&json!({"Chat":{"message":text,"username":peer.username}}));
        for other in self
            .clients
            .values()
            .filter(|p| p.room == peer.room && p.features["chat"] == true)
        {
            if skip_new && other.features["setOthersReadiness"] == true {
                continue;
            }
            other.send(&msg);
        }
    }

    fn ready(&mut self, id: u64, value: &Value) -> Result {
        if self.config.opts.disable_ready {
            return Ok(());
        }
        let sender = &self.clients[&id];
        let user = value["username"].as_str().unwrap_or(&sender.username);
        let Some((&other, _)) = self
            .clients
            .iter()
            .find(|(_, p)| p.room == sender.room && p.username == user)
        else {
            return Ok(());
        };
        if other != id && !sender.controls() {
            return Ok(());
        }
        let ready = if value["isReady"].is_null() {
            None
        } else {
            Some(flag(&value["isReady"]).ok_or("YS027 Invalid readiness")?)
        };
        let manual = flag(&value["manuallyInitiated"]).unwrap_or_default();
        self.clients.get_mut(&other).unwrap().ready = ready;
        let by = (other != id).then_some(self.clients[&id].username.as_str());
        self.broadcast(
            id,
            true,
            false,
            self.clients[&other].ready_event(manual, by),
        );
        if other != id {
            let status = if ready == Some(true) {
                "ready"
            } else {
                "not ready"
            };
            self.chat(
                id,
                &format!("{} is {status}", self.clients[&other].username),
                true,
            );
        }
        Ok(())
    }

    fn authorize(&mut self, id: u64, value: &Value) -> Result {
        let p = self.clients.get_mut(&id).unwrap();
        if !self.gate.may_authenticate(p.ip) {
            return Err("YS023 Try again later");
        }
        let room = match &value["room"] {
            Value::Null => Some(p.room.as_str()),
            Value::String(s) => {
                let s = s.trim();
                (!s.is_empty()).then_some(s)
            }
            _ => None,
        };
        let password = value["password"].as_str().unwrap_or_default();
        if let Some(room) = room
            && valid_controller_password(password)
        {
            if let Some((base, code)) = managed(room) {
                let expected = room_code(base, &self.config.salt, password);
                if room == p.room && bool::from(code.as_bytes().ct_eq(expected.as_bytes())) {
                    p.controller = true;
                    let message = p.controller_event(true);
                    self.broadcast(id, false, false, message);
                    return Ok(());
                }
            } else if !room.starts_with('+') && !room.chars().any(char::is_control) {
                let base = limited(room, 21);
                let name = format!("+{base}:{}", room_code(&base, &self.config.salt, password));
                p.reply(json!({"Set":{"newControlledRoom":{"password":password,"roomName":name}}}));
                return Ok(());
            }
        }
        self.gate.failure(p.ip);
        p.reply(p.controller_event(false));
        Ok(())
    }

    fn set(&mut self, id: u64, key: &str, v: &Value) -> Result {
        let peer = self.clients.get_mut(&id).unwrap();
        if !peer.changes.take(1) {
            return Err("YS026 Too many room updates");
        }
        let room = self.rooms.get_mut(&peer.room).unwrap();
        match key {
            "room" => {
                let name = name(&v["name"], 35)?;
                if peer.room == name {
                    return Ok(());
                }
                self.ensure_space(&name)?;
                self.leave(id, false);
                let peer = self.clients.get_mut(&id).unwrap();
                peer.room = name.clone();
                peer.controller = false;
                peer.sync.sample = None;
                self.rooms.entry(name).or_default();
                self.join(id, false);
            }
            "features" => {
                peer.features = features(v, &peer.version);
                let data =
                    json!({"Set":{"features":{"username":peer.username,"features":peer.features}}});
                self.broadcast(id, false, false, data);
            }
            "file" => {
                let mut file = json!({});
                if let Some(raw) = v["name"].as_str() {
                    let cleaned = clean_text(raw.trim(), 250);
                    if !cleaned.is_empty() {
                        let size = match &v["size"] {
                            Value::Number(n) => n
                                .as_u64()
                                .map(|u| json!(u))
                                .or_else(|| {
                                    n.as_f64()
                                        .filter(|f| f.is_finite() && *f >= 0.0)
                                        .map(|f| json!(f))
                                })
                                .unwrap_or_else(|| json!(0)),
                            Value::String(s) => json!(clean_text(s, 64)),
                            _ => json!(0),
                        };
                        let duration = v["duration"]
                            .as_f64()
                            .filter(|d| d.is_finite() && *d >= 0.0)
                            .unwrap_or_default();
                        file = json!({"name":cleaned,"size":size,"duration":duration});
                        let youtube = &v["yucha_youtube"];
                        if let Some(title) = youtube["title"].as_str() {
                            let height = youtube["height"]
                                .as_u64()
                                .filter(|n| *n <= 16_384)
                                .unwrap_or_default();
                            file["yucha_youtube"] =
                                json!({"title":clean_text(title,400),"height":height});
                        }
                    }
                }
                peer.file = file;
                if !peer.has_file() {
                    peer.sync.sample = None;
                }
                let update = peer.file_update();
                self.broadcast(id, false, false, update);
            }
            "controllerAuth" => self.authorize(id, v)?,
            "ready" => self.ready(id, v)?,
            "playlistChange" | "playlistIndex" => {
                if !peer.controls() {
                    self.playlist(id);
                    return Ok(());
                }
                let change = if key == "playlistChange" {
                    let files: Vec<String> = serde_json::from_value(v["files"].clone())
                        .map_err(|_| "YS028 Invalid playlist")?;
                    if !valid_playlist(&files) {
                        self.playlist(id);
                        return Ok(());
                    }
                    room.playlist = files;
                    room.index = room.index.filter(|n| *n < room.playlist.len());
                    json!({"user":peer.username,"files":room.playlist})
                } else {
                    room.index = if v["index"].is_null() {
                        None
                    } else if let Some(index) = v["index"]
                        .as_u64()
                        .filter(|n| *n < room.playlist.len() as u64)
                    {
                        Some(index as usize)
                    } else {
                        self.playlist(id);
                        return Ok(());
                    };
                    json!({"user":peer.username,"index":room.index})
                };
                room.dirty = true;
                self.broadcast(id, true, false, json!({"Set":{(key):change}}));
            }
            _ => {}
        }
        Ok(())
    }

    pub fn handle(&mut self, id: u64, message: Value) -> Result {
        let obj = message.as_object().ok_or("YS029 Expected a command")?;
        for (k, v) in obj {
            let peer = self.clients.get_mut(&id).ok_or("YS030 Session closed")?;
            if !peer.messages.take(if k == "List" { 6 } else { 1 }) {
                return Err("YS031 Too many commands");
            }
            match k.as_str() {
                "List" => self.list(id),
                "YuchaNudge" => {
                    if let Some(target) = v.as_str() {
                        self.nudge(id, target);
                    }
                }
                "Chat" => {
                    if peer.chats.take(1) {
                        self.chat(id, v.as_str().ok_or("YS032 Invalid chat message")?, false);
                    }
                }
                "Set" => {
                    for (key, value) in v.as_object().ok_or("YS033 Invalid settings")? {
                        self.set(id, key, value)?;
                    }
                }
                "State" => self.state(id, v)?,
                "Error" => return Err("YS034 Client ended session"),
                _ => return Err("YS035 Unknown command"),
            }
        }
        Ok(())
    }

    pub fn tick(&mut self) {
        self.gate.sweep();
        let mut slowest = BTreeMap::new();
        for p in self
            .clients
            .values()
            .filter(|p| p.controls() && p.has_file())
        {
            let clock = &self.rooms[&p.room].clock;
            if clock.paused {
                continue;
            }
            if let Some((pos, at)) = p.sync.sample
                && at >= clock.since
                && at.elapsed() < Duration::from_secs(3)
            {
                let position = pos + at.elapsed().as_secs_f64();
                let sample = slowest.entry(&p.room).or_insert((position, &p.username));
                if sample.0 > position {
                    *sample = (position, &p.username);
                }
            }
        }
        for (name, (position, by)) in slowest {
            let room = self.rooms.get_mut(name).unwrap();
            let clock = &mut room.clock;
            if clock.since.elapsed() >= Duration::from_secs(1) {
                clock.set(position, clock.paused, Some(by.clone()));
            }
        }
        for p in self.clients.values_mut() {
            if let Some(state) = p.sync.state(&self.rooms[&p.room].clock, false, false) {
                p.reply(state);
            }
        }
    }

    pub fn alive(&self, id: u64) -> bool {
        self.clients.get(&id).is_some_and(|p| {
            p.last_state.elapsed() < Duration::from_millis(12_500)
                && !p.failed.load(std::sync::atomic::Ordering::Relaxed)
        })
    }

    pub fn snapshot(&mut self, all: bool) -> (Vec<Snapshot>, Vec<String>) {
        let mut data = Vec::new();
        if self.config.opts.rooms_db_file.is_some() {
            for (name, r) in &mut self.rooms {
                if !temporary(name)
                    && (r.dirty || (all && !r.playlist.is_empty() && !r.clock.paused))
                {
                    data.push(Snapshot {
                        name: name.clone(),
                        playlist: r.playlist.join("\n"),
                        index: r.index,
                        position: r.clock.position(),
                    });
                    r.dirty = false;
                }
            }
        }
        let users = self.clients.values().map(|p| p.version.clone()).collect();
        (data, users)
    }

    pub fn saved(&mut self, data: &[Snapshot], success: bool) {
        for snap in data {
            if let Some(room) = self.rooms.get_mut(&snap.name) {
                if !success {
                    room.dirty = true;
                } else {
                    room.persisted = !snap.playlist.is_empty();
                    if !room.permanent
                        && !room.dirty
                        && room.playlist.is_empty()
                        && !self.clients.values().any(|p| p.room == snap.name)
                    {
                        self.rooms.remove(&snap.name);
                    }
                }
            }
        }
    }
}
