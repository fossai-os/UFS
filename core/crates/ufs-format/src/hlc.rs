//! Hybrid logical clock: wall time in ms + counter + device id.
//!
//! Gives every operation a unique, totally ordered timestamp that stays monotonic even if a
//! computer's clock jumps backwards, and is close to real time (useful in messages to the user).

use crate::DeviceId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc {
    /// Unix time, milliseconds.
    pub wall_ms: u64,
    pub counter: u32,
    pub device: DeviceId,
}

/// Clock of one device.
#[derive(Debug, Clone)]
pub struct Clock {
    device: DeviceId,
    last_wall: u64,
    last_counter: u32,
}

impl Clock {
    pub fn new(device: DeviceId) -> Self {
        Clock { device, last_wall: 0, last_counter: 0 }
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }

    /// Timestamp for a new local event; `physical_ms` is the current system time.
    pub fn tick(&mut self, physical_ms: u64) -> Hlc {
        if physical_ms > self.last_wall {
            self.last_wall = physical_ms;
            self.last_counter = 0;
        } else {
            self.last_counter += 1;
        }
        Hlc { wall_ms: self.last_wall, counter: self.last_counter, device: self.device }
    }

    /// Takes a timestamp seen from another device into account, so later local events order after it.
    pub fn observe(&mut self, remote: &Hlc) {
        if remote.wall_ms > self.last_wall {
            self.last_wall = remote.wall_ms;
            self.last_counter = remote.counter;
        } else if remote.wall_ms == self.last_wall && remote.counter > self.last_counter {
            self.last_counter = remote.counter;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_even_when_clock_goes_back() {
        let mut c = Clock::new(DeviceId::random());
        let a = c.tick(1000);
        let b = c.tick(900);
        let d = c.tick(1000);
        let e = c.tick(1001);
        assert!(a < b && b < d && d < e);
        assert_eq!(e.counter, 0);
    }

    #[test]
    fn observe_orders_after_remote() {
        let mut here = Clock::new(DeviceId::random());
        let mut there = Clock::new(DeviceId::random());
        let r = there.tick(5000);
        here.observe(&r);
        let l = here.tick(100);
        assert!(l > r);
    }
}
