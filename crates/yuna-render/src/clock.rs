//! The device's clock: how long the GPU took for a frame, and when, on the system's
//! `CLOCK_MONOTONIC`.

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::time::{Duration, Instant};

use ash::ext::calibrated_timestamps;
use ash::vk;

use crate::error::RenderError;
use crate::vulkan::Instance;

/// How long the two clocks are taken to run alike once read together. Asking again costs 3 to 10 µs
/// on an AMD GPU, at each frame if this were nothing; two clocks 100 parts in a million apart, more
/// than a machine's are, are 25 µs apart by then.
const CALIBRATION_LIFE: Duration = Duration::from_millis(250);

/// How the queue's timestamps are read as times.
pub(crate) struct DeviceClock {
    /// Nanoseconds a tick.
    period: f64,
    /// The bits of a tick count that hold.
    mask: u64,
    /// What reads the device's clock and `CLOCK_MONOTONIC` together; none on a device that cannot.
    together: Option<calibrated_timestamps::Device>,
}

/// The two clocks, read together.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Calibration {
    read: Instant,
    ticks: u64,
    monotonic: Duration,
}

impl DeviceClock {
    /// What `device`, opened on `physical`, needs enabled to tell `CLOCK_MONOTONIC`'s time.
    pub(crate) const EXTENSION: &std::ffi::CStr = calibrated_timestamps::NAME;

    /// The clock of a queue whose counts hold `bits` bits, a tick every `period` nanoseconds; none
    /// for a queue that tells no time. `calibrated` when the device was opened with
    /// [`DeviceClock::EXTENSION`].
    pub(crate) fn new(
        vulkan: &Instance,
        physical: vk::PhysicalDevice,
        device: &ash::Device,
        (bits, period): (u32, f32),
        calibrated: bool,
    ) -> Option<DeviceClock> {
        if bits == 0 {
            return None;
        }
        let together = calibrated.then(|| {
            let instance = calibrated_timestamps::Instance::new(&vulkan.entry, &vulkan.instance);
            // SAFETY: `physical` comes from this instance, alive, and has the extension; the call
            // fills a vector it sizes.
            let domains =
                unsafe { instance.get_physical_device_calibrateable_time_domains(physical) };
            domains
                .is_ok_and(|domains| {
                    [
                        vk::TimeDomainEXT::DEVICE,
                        vk::TimeDomainEXT::CLOCK_MONOTONIC,
                    ]
                    .iter()
                    .all(|domain| domains.contains(domain))
                })
                .then(|| calibrated_timestamps::Device::new(&vulkan.instance, device))
        });
        Some(DeviceClock {
            period: f64::from(period),
            mask: u64::MAX >> (64 - bits.min(64)),
            together: together.flatten(),
        })
    }

    /// The time from `from` to `to`, two counts of this clock.
    pub(crate) fn between(&self, from: u64, to: u64) -> Duration {
        let ticks = to.wrapping_sub(from) & self.mask;
        Duration::from_nanos((ticks as f64 * self.period) as u64)
    }

    /// `held` if the two clocks still run alike, else the two read together now; none on a device
    /// that cannot.
    pub(crate) fn calibrated(
        &self,
        held: Option<Calibration>,
    ) -> Result<Option<Calibration>, RenderError> {
        let Some(together) = &self.together else {
            return Ok(None);
        };
        if held.is_some_and(|held| held.read.elapsed() < CALIBRATION_LIFE) {
            return Ok(held);
        }
        let asked = [
            vk::CalibratedTimestampInfoEXT::default().time_domain(vk::TimeDomainEXT::DEVICE),
            vk::CalibratedTimestampInfoEXT::default()
                .time_domain(vk::TimeDomainEXT::CLOCK_MONOTONIC),
        ];
        let read = Instant::now();
        // SAFETY: the device is alive, opened with the extension, and tells both clocks
        // (`DeviceClock::new`); `asked` lives for the call, which fills vectors it sizes.
        let (counts, _) = unsafe { together.get_calibrated_timestamps(&asked) }
            .map_err(RenderError::at("read the device's clock"))?;
        let &[ticks, monotonic] = counts.as_slice() else {
            return Ok(None);
        };
        Ok(Some(Calibration {
            read,
            ticks,
            monotonic: Duration::from_nanos(monotonic),
        }))
    }

    /// The time on `CLOCK_MONOTONIC` of `count`, one of this clock's near `calibration`: before it
    /// or after, by less than half of what the counts hold.
    pub(crate) fn monotonic(&self, calibration: &Calibration, count: u64) -> Duration {
        let after = count.wrapping_sub(calibration.ticks) & self.mask;
        if after <= self.mask / 2 {
            let after = self.between(calibration.ticks, count);
            calibration.monotonic.saturating_add(after)
        } else {
            let before = self.between(count, calibration.ticks);
            calibration.monotonic.saturating_sub(before)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A count before the calibration, one after, and both across the count's return to zero.
    #[test]
    fn a_count_is_a_time_before_or_after_the_calibration() {
        let clock = DeviceClock {
            period: 10.0,
            mask: u64::MAX >> (64 - 36),
            together: None,
        };
        let at = Duration::from_secs(5);
        for ticks in [1_000, 0, clock.mask - 3] {
            let calibration = Calibration {
                read: Instant::now(),
                ticks,
                monotonic: at,
            };
            let count = |by: i64| ticks.wrapping_add_signed(by) & clock.mask;
            let time = |by| clock.monotonic(&calibration, count(by));
            assert_eq!(time(0), at);
            assert_eq!(time(7), at + Duration::from_nanos(70));
            assert_eq!(time(-7), at - Duration::from_nanos(70));
        }
    }
}
