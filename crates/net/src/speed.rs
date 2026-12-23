//! How fast the network is, measured from the traffic itself.
//!
//! A picture leaves in one go, and a slow link stretches it: the confirmations for its packets come back as far apart as
//! the slowest part of the way made them. So every picture tells the speed of the link, even one that uses only a small
//! part of it. This sits around the congestion control, which hears of each packet.
//!
//! That one takes every lost packet for a sign of a full link, but some links just lose a few. So it may not go below what
//! the link was measured to carry. If the link gets slower or others use it too, the measurement goes down as well.

use quinn::congestion::{Controller, ControllerFactory, ControllerMetrics, CubicConfig};
use std::{
    any::Any,
    sync::Arc,
    time::{Duration, Instant},
};

/// What a link is taken for before anything is known, in bits per second. Larger pictures soon show if it has more.
const START: f64 = 40e6;
/// Packets sent further apart than this belong to different pictures.
const PAUSE: Duration = Duration::from_millis(3);
/// As much as one measurement covers.
const MOST: u64 = 64 << 10;
/// Less than this says little.
const LEAST: u64 = 4800;
/// Threads are not more punctual than this.
const BLUR: Duration = Duration::from_millis(1);

/// What is known about the way to the other side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub bits_per_second: f64,
    /// Without waiting in line.
    pub round_trip: Duration,
}

/// The state of a connection's link.
pub fn link(conn: &quinn::Connection) -> Option<Link> {
    let m = conn.congestion_state().into_any().downcast::<Measured>().ok()?;
    Some(Link { bits_per_second: m.meter.speed, round_trip: m.round_trip })
}

pub(crate) struct MeasuredConfig(pub Arc<CubicConfig>);

impl ControllerFactory for MeasuredConfig {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        let inner = self.0.clone().build(now, mtu);
        Box::new(Measured { inner, meter: Meter::default(), round_trip: Duration::ZERO })
    }
}

struct Measured {
    inner: Box<dyn Controller>,
    meter: Meter,
    round_trip: Duration,
}

impl Controller for Measured {
    fn on_sent(&mut self, now: Instant, bytes: u64, last: u64) {
        self.inner.on_sent(now, bytes, last);
    }

    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, app_limited: bool, rtt: &quinn_proto::RttEstimator) {
        self.round_trip = rtt.min();
        self.meter.confirmed(now, sent, bytes, !app_limited, self.round_trip);
        self.inner.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app_limited: bool, largest: Option<u64>) {
        if in_flight == 0 {
            self.meter.finish(self.round_trip);
        }
        self.inner.on_end_acks(now, in_flight, app_limited, largest);
    }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, lost: u64) {
        // Nothing arrives at all anymore, so what was measured before says nothing.
        self.meter.known &= !persistent;
        self.inner.on_congestion_event(now, sent, persistent, lost);
    }

    fn on_mtu_update(&mut self, mtu: u16) {
        self.inner.on_mtu_update(mtu);
    }

    fn window(&self) -> u64 {
        self.inner.window().max(self.meter.carries(self.round_trip))
    }

    fn metrics(&self) -> ControllerMetrics {
        self.inner.metrics()
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self { inner: self.inner.clone_box(), meter: self.meter.clone(), round_trip: self.round_trip })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[derive(Clone)]
struct Meter {
    speed: f64,
    /// The speed was measured, not assumed.
    known: bool,
    /// When packets of the current burst were confirmed, and how many bytes each time.
    arrivals: Vec<(Instant, u64)>,
    bytes: u64,
    sent: Option<(Instant, Instant)>,
    /// More was waiting to be sent than the congestion control let through.
    held_back: bool,
}

impl Default for Meter {
    fn default() -> Self {
        Self { speed: START, known: false, arrivals: vec![], bytes: 0, sent: None, held_back: false }
    }
}

impl Meter {
    /// How many bytes are on the way when the link is just full.
    fn carries(&self, round_trip: Duration) -> u64 {
        if self.known { (self.speed / 8.0 * round_trip.as_secs_f64()) as u64 } else { 0 }
    }

    fn confirmed(&mut self, now: Instant, sent: Instant, bytes: u64, held_back: bool, round_trip: Duration) {
        if self.bytes >= MOST || self.sent.is_some_and(|(_, last)| sent > last + PAUSE) {
            self.finish(round_trip);
        }
        let (first, last) = self.sent.unwrap_or((sent, sent));
        self.sent = Some((first.min(sent), last.max(sent)));
        self.bytes += bytes;
        self.held_back |= held_back;
        match self.arrivals.last_mut() {
            Some((at, n)) if *at == now => *n += bytes,
            _ => self.arrivals.push((now, bytes)),
        }
    }

    fn finish(&mut self, round_trip: Duration) {
        let Some((first, last)) = self.sent.take() else { return };
        let mut arrivals = std::mem::take(&mut self.arrivals);
        let (all, held_back) = (std::mem::take(&mut self.bytes), std::mem::take(&mut self.held_back));
        // The other side waits a while before it confirms a packet that comes alone, which the last one often does.
        if arrivals.len() > 2 && arrivals.last().is_some_and(|a| a.1 <= 1500) {
            arrivals.pop();
        }
        if all < LEAST {
            return;
        }
        let (Some(start), Some(end)) = (arrivals.first(), arrivals.last()) else { return };
        let (took, sending) = (end.0 - start.0, last - first);
        let speed = |bytes: u64, time: Duration| bytes as f64 * 8.0 / time.max(BLUR).as_secs_f64();
        // The link did all of it since the first packet left, and probably had other things to do as well. A busy computer
        // reads several confirmations at once, as if they had come fast, but this cannot be fooled that way.
        let at_least = speed(arrivals.iter().map(|a| a.1).sum(), (end.0 - first).saturating_sub(round_trip));
        // How far apart they came, where the first ones started the clock. Packets that arrive as slowly as they were
        // sent only show that the link can do that.
        let apart = speed(arrivals[1..].iter().map(|a| a.1).sum(), took.max(sending));
        self.known = true;
        if at_least > self.speed {
            self.speed += (at_least - self.speed) * 0.3;
        } else if apart < self.speed && took > BLUR && (held_back || took > sending.mul_f32(1.25) + BLUR / 2) {
            // A short delay may be a busy computer, a long one is the link.
            let sure = took.as_secs_f64() / (took.as_secs_f64() + 0.025);
            self.speed += (apart.max(at_least) - self.speed) * sure;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends pictures over a link of this speed, each packet confirmed as it leaves the slowest part, with the last one late.
    fn send(m: &mut Meter, start: Instant, pictures: u32, bytes: u64, bits_per_second: f64) -> Instant {
        let mut free = start;
        for i in 0..pictures {
            let sent = start + Duration::from_millis(16) * i;
            free = free.max(sent);
            let packets = bytes / 1200;
            for p in 0..packets {
                free += Duration::from_secs_f64(1200.0 * 8.0 / bits_per_second);
                let late = if p == packets - 1 { Duration::from_millis(20) } else { Duration::ZERO };
                m.confirmed(free + Duration::from_millis(5) + late, sent, 1200, false, Duration::from_millis(5));
            }
        }
        start + Duration::from_millis(16) * pictures
    }

    fn close(m: &Meter, to: f64) -> bool {
        (0.8..1.2).contains(&(m.speed / to))
    }

    #[test]
    fn finds_the_speed_of_a_slow_link() {
        for speed in [2e6, 10e6, 50e6] {
            let mut m = Meter::default();
            send(&mut m, Instant::now(), 60, 60_000, speed);
            assert!(close(&m, speed), "{speed}: {}", m.speed);
        }
    }

    #[test]
    fn small_pictures_show_a_link_that_became_faster() {
        let mut m = Meter::default();
        let t = send(&mut m, Instant::now(), 60, 60_000, 4e6);
        // Each uses a tenth of what the link could do.
        send(&mut m, t + Duration::from_secs(5), 120, 8400, 30e6);
        assert!(close(&m, 30e6), "{}", m.speed);
    }

    #[test]
    fn only_a_measured_link_keeps_the_window_open() {
        let mut m = Meter::default();
        assert_eq!(m.carries(Duration::from_millis(40)), 0);
        send(&mut m, Instant::now(), 60, 60_000, 20e6);
        let carries = m.carries(Duration::from_millis(40));
        assert!((80_000..120_000).contains(&carries), "{carries}");
    }

    /// A busy computer looks only now and then, and then sees many confirmations at the same time.
    #[test]
    fn a_busy_computer_does_not_make_a_link_look_fast() {
        let (mut m, start, mut free) = (Meter::default(), Instant::now(), 0.0f64);
        for i in 0..200 {
            let sent = f64::from(i) * 0.05;
            free = free.max(sent);
            for _ in 0..12 {
                free += 1200.0 * 8.0 / 4e6;
                let seen = ((free + 0.005) / 0.02).ceil() * 0.02;
                let at = |s: f64| start + Duration::from_secs_f64(s);
                m.confirmed(at(seen), at(sent), 1200, false, Duration::from_millis(5));
            }
        }
        assert!(m.speed < 8e6 && m.speed > 2e6, "{}", m.speed);
    }

    #[test]
    fn a_fast_link_stays_fast() {
        let mut m = Meter::default();
        let t = send(&mut m, Instant::now(), 120, 100_000, 1e9);
        assert!(m.speed > 400e6, "{}", m.speed);
        // A few small pictures whose confirmations were held up on the way.
        let was = m.speed;
        send(&mut m, t + Duration::from_secs(1), 2, 12_000, 30e6);
        assert!(m.speed > was * 0.6, "{} after {was}", m.speed);
    }
}
