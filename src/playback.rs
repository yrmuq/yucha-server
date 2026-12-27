use serde_json::{Value, json};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub fn timestamp() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn flag(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_u64() {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    })
}

pub struct Playback {
    pub paused: bool,
    position: f64,
    pub since: Instant,
    pub by: Option<String>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            paused: true,
            position: 0.0,
            since: Instant::now(),
            by: None,
        }
    }
}

impl Playback {
    pub fn position(&self) -> f64 {
        self.position
            + if self.paused {
                0.0
            } else {
                self.since.elapsed().as_secs_f64()
            }
    }

    pub fn set(&mut self, position: f64, paused: bool, by: Option<String>) {
        self.since = Instant::now();
        self.position = position;
        self.paused = paused;
        self.by = by;
    }
}

#[derive(Default)]
pub struct Sync {
    server_ignore: u64,
    client_ignore: u64,
    rtt: f64,
    average: f64,
    delay: f64,
    client_time: Option<(f64, Instant)>,
    pub sample: Option<(f64, Instant)>,
}

impl Sync {
    pub fn state(&mut self, clock: &Playback, force: bool, seek: bool) -> Option<Value> {
        if force {
            self.server_ignore += 1;
        } else if self.server_ignore != 0 {
            return None;
        }
        let mut state = json!({
            "ping":{"latencyCalculation":timestamp(),"serverRtt":self.rtt},
            "playstate":{"position":clock.position(),"paused":clock.paused,"doSeek":seek,"setBy":clock.by}
        });
        if let Some((ts, at)) = self.client_time.take() {
            state["ping"]["clientLatencyCalculation"] = json!(ts + at.elapsed().as_secs_f64());
        }
        if self.server_ignore != 0 {
            state["ignoringOnTheFly"]["server"] = json!(self.server_ignore);
        }
        if self.client_ignore != 0 {
            state["ignoringOnTheFly"]["client"] = json!(self.client_ignore);
            self.client_ignore = 0;
        }
        Some(json!({"State":state}))
    }

    fn ping(&mut self, ping: &Value) {
        if let Some(ts) = ping["clientLatencyCalculation"]
            .as_f64()
            .filter(|v| *v > 0.0)
        {
            self.client_time = Some((ts, Instant::now()));
        }
        if let Some(ts) = ping["latencyCalculation"].as_f64() {
            let rtt = timestamp() - ts;
            let peer = ping["clientRtt"].as_f64().unwrap_or_default();
            if (0.0..=12.5).contains(&rtt) && peer >= 0.0 {
                self.rtt = rtt;
                self.average = if self.average == 0.0 {
                    rtt
                } else {
                    0.85 * self.average + 0.15 * rtt
                };
                self.delay = (self.average / 2.0 + (rtt - peer).max(0.0)).min(3.0);
            }
        }
    }

    pub fn update(&mut self, state: &Value, clock: &Playback) -> Option<(f64, bool, bool)> {
        let ignore = &state["ignoringOnTheFly"];
        if Some(self.server_ignore) == ignore["server"].as_u64() {
            self.server_ignore = 0;
        }
        if let Some(n) = ignore["client"].as_u64() {
            self.client_ignore = n;
        }
        self.ping(&state["ping"]);
        if self.server_ignore != 0 {
            return None;
        }
        let play = &state["playstate"];
        let pos = play["position"]
            .as_f64()
            .filter(|v| (-86_400.0..=315_576_000.0).contains(v))?;
        let paused = flag(&play["paused"]).unwrap_or(clock.paused);
        let seek = flag(&play["doSeek"]).unwrap_or_default();
        let pos = pos + if paused { 0.0 } else { self.delay };
        self.sample = Some((pos, Instant::now()));
        (paused != clock.paused || seek).then_some((pos, paused, seek))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignore_stale_playback_until_latest_ack() {
        let clock = Playback::default();
        let mut s = Sync::default();
        s.state(&clock, true, true);
        s.state(&clock, true, true);
        assert!(s.state(&clock, false, false).is_none());
        let mut response = json!({"ignoringOnTheFly":{"server":1,"client":3},"playstate":{"position":42,"paused":0}});
        assert_eq!(s.update(&response, &clock), None);
        response["ignoringOnTheFly"]["server"] = json!(2);
        assert_eq!(s.update(&response, &clock), Some((42.0, false, false)));
        assert_eq!(
            s.state(&clock, false, false).unwrap()["State"]["ignoringOnTheFly"]["client"],
            3
        );
        assert!(
            s.state(&clock, false, false).unwrap()["State"]
                .get("ignoringOnTheFly")
                .is_none()
        );
    }
}
