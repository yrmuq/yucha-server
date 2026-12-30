use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant},
};

pub struct Bucket {
    capacity: f64,
    rate: f64,
    available: f64,
    updated: Instant,
}

impl Bucket {
    pub fn new(burst: u32, per_second: f64) -> Self {
        Self {
            capacity: burst.into(),
            available: burst.into(),
            rate: per_second,
            updated: Instant::now(),
        }
    }

    fn available_at(&self, now: Instant) -> f64 {
        (self.available + now.saturating_duration_since(self.updated).as_secs_f64() * self.rate)
            .min(self.capacity)
    }

    fn has_at(&self, cost: u32, now: Instant) -> bool {
        self.available_at(now) >= f64::from(cost)
    }

    fn take_at(&mut self, cost: u32, now: Instant) -> bool {
        self.available = self.available_at(now);
        self.updated = now;
        if self.available < f64::from(cost) {
            return false;
        }
        self.available -= f64::from(cost);
        true
    }

    pub fn take(&mut self, cost: u32) -> bool {
        self.take_at(cost, Instant::now())
    }
}

struct Network {
    open: u16,
    connections: Bucket,
    attempts: Bucket,
    failures: u8,
    last_failure: Option<Instant>,
    blocked_until: Instant,
}

impl Network {
    fn new() -> Self {
        Self {
            open: 0,
            connections: Bucket::new(48, 4.0),
            attempts: Bucket::new(16, 0.5),
            failures: 0,
            last_failure: None,
            blocked_until: Instant::now(),
        }
    }
}

pub struct Gate {
    clients: HashMap<IpAddr, Network>,
    global: Bucket,
    open: u16,
    max_open: u16,
    max_per_ip: u16,
}

pub fn network(addr: IpAddr) -> IpAddr {
    match addr.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(((u128::from(v6) >> 64) << 64).into()),
        ip => ip,
    }
}

impl Gate {
    pub fn new(max_open: u16, max_per_ip: u16) -> Self {
        Self {
            clients: HashMap::new(),
            global: Bucket::new(96, 32.0),
            open: 0,
            max_open,
            max_per_ip,
        }
    }

    pub fn open(&mut self, ip: IpAddr) -> bool {
        if self.open >= self.max_open {
            return false;
        }
        let now = Instant::now();
        if let Some(client) = self.clients.get_mut(&ip) {
            if client.open >= self.max_per_ip
                || client.blocked_until > now
                || !client.connections.has_at(1, now)
                || !self.global.take_at(1, now)
            {
                return false;
            }
            client.connections.take_at(1, now);
            client.open += 1;
            self.open += 1;
            return true;
        }
        if !self.global.has_at(1, now) {
            return false;
        }
        if self.clients.len() >= 4096 {
            self.sweep();
            if self.clients.len() >= 4096 {
                let Some(&oldest) = self
                    .clients
                    .iter()
                    .filter(|(_, c)| c.open == 0 && c.blocked_until <= now)
                    .min_by_key(|(_, c)| (c.failures > 0, c.connections.updated))
                    .map(|(k, _)| k)
                else {
                    return false;
                };
                self.clients.remove(&oldest);
            }
        }
        self.global.take_at(1, now);
        let mut client = Network::new();
        client.connections.take_at(1, now);
        client.open = 1;
        self.clients.insert(ip, client);
        self.open += 1;
        true
    }

    pub fn close(&mut self, ip: IpAddr) {
        if let Some(client) = self.clients.get_mut(&ip) {
            client.open = client.open.saturating_sub(1);
            self.open = self.open.saturating_sub(1);
        }
    }

    pub fn sweep(&mut self) {
        self.clients.retain(|_, c| {
            c.open != 0
                || c.connections.updated.elapsed() < Duration::from_secs(300)
                || c.last_failure
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(300))
        });
    }

    pub fn may_login(&self, ip: IpAddr) -> bool {
        self.clients
            .get(&ip)
            .is_some_and(|c| c.blocked_until <= Instant::now())
    }

    pub fn may_authenticate(&mut self, ip: IpAddr) -> bool {
        self.clients
            .get_mut(&ip)
            .is_some_and(|c| c.blocked_until <= Instant::now() && c.attempts.take(1))
    }

    pub fn failure(&mut self, ip: IpAddr) {
        if let Some(c) = self.clients.get_mut(&ip) {
            if c.last_failure
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(300))
            {
                c.failures = 0;
            }
            c.last_failure = Some(Instant::now());
            c.failures = c.failures.saturating_add(1);
            if c.failures >= 5 {
                c.blocked_until =
                    Instant::now() + Duration::from_secs(1 << (c.failures - 4).min(7));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_have_stable_limits() {
        let ip = network("::ffff:192.0.2.1".parse().unwrap());
        assert_eq!(ip, "192.0.2.1".parse::<IpAddr>().unwrap());
        let other = network("2001:db8::1".parse().unwrap());
        assert_eq!(other, network("2001:db8::2".parse().unwrap()));
        let mut gate = Gate::new(2, 1);
        assert!(gate.open(ip));
        assert!(!gate.open(ip));
        for _ in 0..5 {
            gate.failure(ip);
        }
        assert!(!gate.may_authenticate(ip));
        gate.close(ip);
        assert!(!gate.open(ip));
        assert!(gate.open(other));
    }
    #[test]
    fn reconnects_behind_nat_do_not_share_the_controller_budget() {
        let ip = "192.0.2.1".parse().unwrap();
        let mut gate = Gate::new(128, 16);
        for _ in 0..3 {
            for _ in 0..16 {
                assert!(gate.open(ip));
                assert!(gate.may_login(ip));
            }
            for _ in 0..16 {
                gate.close(ip);
            }
        }
    }

    #[test]
    fn bursts_are_bounded() {
        let mut bucket = Bucket::new(8, 0.0);
        assert!(bucket.take(7));
        assert!(!bucket.take(2));
        assert!(bucket.take(1));
    }

    #[test]
    fn global_exhaustion_does_not_fill_table_or_drain_peer() {
        let mut gate = Gate::new(1024, 16);
        let peer: IpAddr = "192.0.2.1".parse().unwrap();
        assert!(gate.open(peer));
        gate.close(peer);
        gate.global = Bucket::new(0, 0.0);
        let before = gate.clients[&peer].connections.available;
        assert!(!gate.open(peer));
        assert_eq!(gate.clients[&peer].connections.available, before);
        for i in 1u32..=200 {
            let ip = IpAddr::from(std::net::Ipv4Addr::from(0x0a00_0000 + i));
            assert!(!gate.open(ip));
        }
        assert_eq!(gate.clients.len(), 1);
    }

    #[test]
    fn idle_table_evicts_oldest_and_keeps_blocked_entries() {
        let mut gate = Gate::new(128, 16);
        gate.global = Bucket::new(10_000, 10_000.0);
        let blocked = IpAddr::from(std::net::Ipv4Addr::new(198, 51, 100, 1));
        assert!(gate.open(blocked));
        for _ in 0..5 {
            gate.failure(blocked);
        }
        gate.close(blocked);
        for i in 1u32..4096 {
            let ip = IpAddr::from(std::net::Ipv4Addr::from(0x0a00_0000 + i));
            assert!(gate.open(ip));
            gate.close(ip);
        }
        assert_eq!(gate.clients.len(), 4096);
        let newcomer = IpAddr::from(std::net::Ipv4Addr::new(203, 0, 113, 9));
        assert!(gate.open(newcomer));
        assert_eq!(gate.clients.len(), 4096);
        assert!(!gate.may_login(blocked));
    }
}
